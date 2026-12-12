use std::{collections::{BTreeSet,VecDeque},sync::{Arc,Condvar,Mutex,atomic::{AtomicBool,Ordering}},thread,time::{Duration,Instant}};
use anyhow::{Result,anyhow,ensure};
use crate::{event::Event,transport::{Transport,Abort}};

struct Session {transport:Mutex<Box<dyn Transport>>,abort:Abort,valid:AtomicBool,keys:Mutex<BTreeSet<u32>>}
enum WorkKind {Batch(Vec<Event>),Release,Geometry([u32;2],[u32;2])}
struct Work {session:Arc<Session>,kind:WorkKind,ticket:u64,created:Instant}
impl Work {fn len(&self)->usize{match &self.kind{WorkKind::Batch(e)=>e.len(),_=>1}}fn moves(&self)->bool{matches!(&self.kind,WorkKind::Batch(e)if !e.is_empty()&&e.iter().all(Event::is_move))}}
struct State {queue:VecDeque<Work>,queued:usize,session:Option<Arc<Session>>,generation:u64,ticket:u64,flush_ticket:u64,inflight:Option<(u64,usize,Instant)>,closing:bool,done:bool,error:Option<String>,sent:u64,coalesced:u64,dropped:u64,next_move:Instant,latencies:VecDeque<(Instant,f64,f64)>}
struct Inner {state:Mutex<State>,changed:Condvar,capacity:usize,interval:Duration,on_failure:Arc<dyn Fn(String)+Send+Sync>}
#[derive(Clone)]
pub struct Scheduler {inner:Arc<Inner>,worker:Arc<Mutex<Option<thread::JoinHandle<()>>>>}
#[derive(Clone,Debug,Default,serde::Serialize)]
pub struct SchedulerStats {pub pending:usize,pub oldest_ms:f64,pub sent:u64,pub coalesced:u64,pub dropped:u64,pub queue_p95_ms:f64,pub send_p95_ms:f64,pub samples:usize,pub error:Option<String>}
impl Scheduler {
    pub fn new(capacity:usize,move_rate:u32,on_failure:Arc<dyn Fn(String)+Send+Sync>)->Result<Self>{ensure!(capacity>0&&move_rate<=8000,"发送队列容量或速率无效");let inner=Arc::new(Inner{state:Mutex::new(State{queue:VecDeque::new(),queued:0,session:None,generation:0,ticket:0,flush_ticket:0,inflight:None,closing:false,done:false,error:None,sent:0,coalesced:0,dropped:0,next_move:Instant::now(),latencies:VecDeque::new()}),changed:Condvar::new(),capacity,interval:if move_rate==0{Duration::ZERO}else{Duration::from_secs_f64(1./move_rate as f64)},on_failure});let cloned=inner.clone();let worker=thread::Builder::new().name("event-writer".into()).spawn(move||Self::run(cloned))?;Ok(Self{inner,worker:Arc::new(Mutex::new(Some(worker)))})}
    pub fn bind(&self,transport:Option<Box<dyn Transport>>)->Result<u64>{let next=transport.map(|t|{let abort=t.abort_handle();Arc::new(Session{transport:Mutex::new(t),abort,valid:AtomicBool::new(true),keys:Mutex::new(BTreeSet::new())})});let old;let generation;{let mut s=self.inner.state.lock().unwrap();ensure!(!s.closing,"发送器正在退出");old=s.session.take();if let Some(old)=&old{old.valid.store(false,Ordering::Release);}s.dropped+=s.queued as u64;s.queue.clear();s.queued=0;s.generation+=1;s.error=None;s.latencies.clear();s.next_move=Instant::now();s.session=next;generation=s.generation;self.inner.changed.notify_all();}if let Some(old)=old{(old.abort)();}Ok(generation)}
    pub fn submit(&self,event:Event)->Result<()>{self.submit_batch(vec![event])}
    pub fn submit_batch(&self,events:Vec<Event>)->Result<()>{if events.is_empty(){let s=self.inner.state.lock().unwrap();ensure!(!s.closing&&s.session.as_ref().is_some_and(|s|s.valid.load(Ordering::Acquire)),"控制会话未连接");return Ok(())}self.enqueue(WorkKind::Batch(events),false)}
    fn discard_locked(s:&mut State)->usize{let before=s.queued;s.queue.retain(|w|!w.moves());s.queued=s.queue.iter().map(Work::len).sum();let dropped=before-s.queued;s.dropped+=dropped as u64;dropped}
    pub fn discard_moves(&self)->usize{let mut s=self.inner.state.lock().unwrap();let n=Self::discard_locked(&mut s);self.inner.changed.notify_all();n}
    fn enqueue(&self,kind:WorkKind,discard:bool)->Result<()>{
        let failed;
        {let mut s=self.inner.state.lock().unwrap();let count=match &kind{WorkKind::Batch(e)=>e.len(),_=>1};
            let session=s.session.clone().filter(|session|session.valid.load(Ordering::Acquire));if s.closing||session.is_none(){s.dropped+=count as u64;return Err(anyhow!("控制会话未连接或已失效"))}let session=session.unwrap();if discard{Self::discard_locked(&mut s);}
            s.ticket+=1;let mut work=Work{session:session.clone(),kind,ticket:s.ticket,created:Instant::now()};
            if work.moves()&&count<=self.inner.capacity {
                let trailing=s.queue.iter().rev().take_while(|w|w.moves()).count();let mut merged=Vec::<Event>::new();let mut old_count=0;
                for old in s.queue.iter().skip(s.queue.len()-trailing){old_count+=old.len();if let WorkKind::Batch(events)=&old.kind{for event in events{merge_move(&mut merged,event.clone());}}}
                if let WorkKind::Batch(events)=&work.kind{for event in events{merge_move(&mut merged,event.clone());}}
                if s.queued-old_count+merged.len()<=self.inner.capacity {for _ in 0..trailing{let old=s.queue.pop_back().unwrap();work.ticket=work.ticket.min(old.ticket);work.created=work.created.min(old.created);}s.queued=s.queued-old_count+merged.len();s.coalesced+=(old_count+count-merged.len()) as u64;work.kind=WorkKind::Batch(merged);s.queue.push_back(work);self.inner.changed.notify_all();return Ok(())}
            }
            if s.queued+count>self.inner.capacity {s.dropped+=count as u64;if work.moves()&&count<=self.inner.capacity{return Err(anyhow!("MOVE 队列已满"))}session.valid.store(false,Ordering::Release);s.error=Some("关键输入队列容量不足，会话已终止".into());s.dropped+=s.queued as u64;s.queue.clear();s.queued=0;failed=Some(session);self.inner.changed.notify_all();}else{s.queued+=count;s.queue.push_back(work);self.inner.changed.notify_all();return Ok(())}
        }
        if let Some(session)=failed{(session.abort)();(self.inner.on_failure)("关键输入队列容量不足，会话已终止".into());}Err(anyhow!("关键输入队列容量不足"))
    }
    pub fn release_all(&self,discard:bool)->Result<()>{self.enqueue(WorkKind::Release,discard)}
    pub fn geometry(&self,device:[u32;2],video:[u32;2])->Result<()>{ensure!(device.iter().chain(&video).all(|n|(1..=65535).contains(n)),"坐标尺寸无效");self.enqueue(WorkKind::Geometry(device,video),true)}
    pub fn flush(&self,timeout:Duration)->bool{let deadline=Instant::now()+timeout;let mut s=self.inner.state.lock().unwrap();let generation=s.generation;let target=s.ticket;s.flush_ticket=s.flush_ticket.max(target);self.inner.changed.notify_all();loop{if s.generation!=generation||s.error.is_some(){return false}if !s.queue.iter().any(|w|w.ticket<=target)&&s.inflight.is_none_or(|w|w.0>target){return true}let Some(remaining)=deadline.checked_duration_since(Instant::now())else{return false};s=self.inner.changed.wait_timeout(s,remaining).unwrap().0;}}
    fn execute(inner:&Inner,work:&Work)->Result<usize>{
        ensure!(work.session.valid.load(Ordering::Acquire),"过期控制会话");let mut transport=work.session.transport.lock().unwrap();
        match &work.kind {
            WorkKind::Batch(events)=>{let mut keys=work.session.keys.lock().unwrap().clone();for event in events{if let Event::Key{keycode,down}=event{if *down{ensure!(keys.contains(keycode)||keys.len()<inner.capacity,"按下键注册表已满");keys.insert(*keycode);}else{keys.remove(keycode);}}}transport.send_batch(events)?;*work.session.keys.lock().unwrap()=keys;Ok(events.len())}
            WorkKind::Release|WorkKind::Geometry(..)=>{transport.release_all()?;let keys:Vec<_>=work.session.keys.lock().unwrap().iter().map(|key|Event::Key{keycode:*key,down:false}).collect();transport.send_batch(&keys)?;work.session.keys.lock().unwrap().clear();if let WorkKind::Geometry(device,video)=work.kind{ensure!(work.session.valid.load(Ordering::Acquire),"坐标更新会话已过期");transport.geometry(device,video)?;}Ok(keys.len())}
        }
    }
    fn run(inner:Arc<Inner>){loop {
        let (work,final_release)={let mut s=inner.state.lock().unwrap();loop{
            while s.queue.is_empty()&&!s.closing{s=inner.changed.wait(s).unwrap();}
            if let Some(first)=s.queue.front(){let delay=s.next_move.saturating_duration_since(Instant::now());if first.moves()&&!delay.is_zero()&&!s.closing&&first.ticket>s.flush_ticket&&s.queue.iter().all(Work::moves){s=inner.changed.wait_timeout(s,delay).unwrap().0;continue}
                let work=s.queue.pop_front().unwrap();s.queued-=work.len();if work.moves(){s.next_move=s.next_move.max(Instant::now())+inner.interval;}s.inflight=Some((work.ticket,work.len(),work.created));break(work,false)
            }else if let Some(session)=s.session.clone().filter(|x|x.valid.load(Ordering::Acquire)){s.ticket+=1;let work=Work{session,kind:WorkKind::Release,ticket:s.ticket,created:Instant::now()};s.inflight=Some((work.ticket,1,work.created));break(work,true)}else{s.done=true;inner.changed.notify_all();return}
        }};
        let started=Instant::now();let result=Self::execute(&inner,&work);let finished=Instant::now();let mut notify=None;
        {let mut s=inner.state.lock().unwrap();match result{Ok(sent)=>{s.sent+=sent as u64;if s.session.as_ref().is_some_and(|current|Arc::ptr_eq(current,&work.session))&&work.session.valid.load(Ordering::Acquire)&&matches!(work.kind,WorkKind::Batch(_)){s.latencies.push_back((finished,started.duration_since(work.created).as_secs_f64()*1000.,finished.duration_since(started).as_secs_f64()*1000.));while s.latencies.len()>512{s.latencies.pop_front();}}},Err(e)=>{if work.session.valid.swap(false,Ordering::AcqRel){let error=format!("{e:#}");if s.session.as_ref().is_some_and(|current|Arc::ptr_eq(current,&work.session)){s.error=Some(error.clone());s.dropped+=s.queued as u64;s.queue.clear();s.queued=0;}s.dropped+=work.len() as u64;notify=Some(error);}}}s.inflight=None;if final_release{s.done=true;}inner.changed.notify_all();}
        if let Some(error)=notify{(work.session.abort)();let _=std::panic::catch_unwind(std::panic::AssertUnwindSafe(||(inner.on_failure)(error)));}
        if final_release{return}
    }}
    pub fn stats(&self)->SchedulerStats{let s=self.inner.state.lock().unwrap();let now=Instant::now();let samples:Vec<_>=s.latencies.iter().filter(|v|now.duration_since(v.0)<=Duration::from_secs(5)).collect();let percentile=|field:usize|{let mut v:Vec<_>=samples.iter().map(|s|if field==1{s.1}else{s.2}).collect();v.sort_by(f64::total_cmp);if v.is_empty(){0.}else{v[(95*v.len()).div_ceil(100)-1]}};let oldest=s.queue.iter().map(|w|w.created).chain(s.inflight.iter().map(|w|w.2)).min().map_or(0.,|t|now.duration_since(t).as_secs_f64()*1000.);SchedulerStats{pending:s.queued+s.inflight.map_or(0,|w|w.1),oldest_ms:oldest,sent:s.sent,coalesced:s.coalesced,dropped:s.dropped,queue_p95_ms:percentile(1),send_p95_ms:percentile(2),samples:samples.len(),error:s.error.clone()}}
    pub fn close(&self,timeout:Duration)->bool{let deadline=Instant::now()+timeout;let mut s=self.inner.state.lock().unwrap();s.closing=true;Self::discard_locked(&mut s);self.inner.changed.notify_all();while !s.done{let Some(remaining)=deadline.checked_duration_since(Instant::now())else{let session=s.session.clone();s.error.get_or_insert("发送器退出超时".into());drop(s);if let Some(session)=session{session.valid.store(false,Ordering::Release);(session.abort)();}return false};s=self.inner.changed.wait_timeout(s,remaining).unwrap().0;}let ok=s.error.is_none();drop(s);if let Some(worker)=self.worker.lock().unwrap().take(){let _=worker.join();}ok}
}
fn merge_move(events:&mut Vec<Event>,event:Event){if let Event::Touch{pointer_id,..}=&event{events.retain(|old|!matches!(old,Event::Touch{pointer_id:old_id,..}if old_id==pointer_id));}events.push(event);}
