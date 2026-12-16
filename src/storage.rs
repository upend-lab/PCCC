use std::{env,fs,io::Write,path::{Path,PathBuf},sync::{Mutex,OnceLock},time::{SystemTime,UNIX_EPOCH}};
use anyhow::{Context,Result,anyhow,ensure};
use serde_json::{Value,json};
use sha2::{Digest,Sha256};
use crate::{
    embedded::IS_STANDALONE,
    profile::{DEFAULT_PROFILE_JSON, DESKTOP_PROFILE_JSON, MOBA_HOK_PROFILE_JSON, Profile},
    video::VideoSettings,
};

static WRITE_LOCK:Mutex<()>=Mutex::new(());
pub fn revision(path:&Path)->Result<Option<String>>{match fs::read(path){Ok(bytes)=>Ok(Some(format!("{:x}",Sha256::digest(bytes)))),Err(e)if e.kind()==std::io::ErrorKind::NotFound=>Ok(None),Err(e)=>Err(e.into())}}
fn stage(path:&Path,payload:&[u8])->Result<tempfile::NamedTempFile>{let mut file=tempfile::Builder::new().prefix(&format!(".{}.",path.file_name().unwrap_or_default().to_string_lossy())).suffix(".tmp").tempfile_in(path.parent().unwrap_or(Path::new(".")))?;file.write_all(payload)?;file.flush()?;file.as_file().sync_all()?;Ok(file)}
fn write_unlocked(path:&Path,value:&Value,validator:&dyn Fn(&Value)->Result<()>,recover:bool)->Result<()> {
    validator(value)?;Profile::assert_finite(value)?;let mut payload=serde_json::to_vec_pretty(value)?;payload.push(b'\n');let parent=path.parent().unwrap_or(Path::new("."));fs::create_dir_all(parent)?;
    let file=stage(path,&payload)?;let staged:Value=serde_json::from_slice(&fs::read(file.path())?)?;validator(&staged)?;
    if path.exists(){let old=fs::read(path)?;let validation=serde_json::from_slice::<Value>(&old).map_err(anyhow::Error::from).and_then(|v|validator(&v));
        let backup=if let Err(error)=validation{if !recover{return Err(error)}path.with_file_name(format!("{}.corrupt-{}",path.file_name().unwrap_or_default().to_string_lossy(),SystemTime::now().duration_since(UNIX_EPOCH)?.as_nanos()))}else{path.with_file_name(format!("{}.bak",path.file_name().unwrap_or_default().to_string_lossy()))};
        stage(&backup,&old)?.persist(&backup).map_err(|e|e.error)?;
    }
    file.persist(path).map_err(|e|e.error)?;Ok(())
}
pub fn atomic_write_json(path:&Path,value:&Value,validator:impl Fn(&Value)->Result<()>,recover:bool)->Result<()>{let _guard=WRITE_LOCK.lock().map_err(|_|anyhow!("配置写入锁异常"))?;write_unlocked(path,value,&validator,recover)}
pub fn save_profile(path:&Path,profile:&Profile,expected:Option<&Option<String>>)->Result<()> {
    let _guard=WRITE_LOCK.lock().map_err(|_|anyhow!("配置写入锁异常"))?;
    if let Some(expected)=expected{ensure!(&revision(path)?==expected,"配置文件已被其他编辑修改，请重新打开后编辑，避免覆盖新内容");}
    write_unlocked(path,&profile.value,&|v|Profile::compile(v.clone()).map(|_|()),false)
}
pub fn validate_settings(value:&Value)->Result<()> {ensure!(value.is_object(),"设置必须是 JSON 对象");ensure!(value.get("serial").is_none_or(|v|v.is_null()||v.is_string()),"设备序列号必须是字符串");ensure!(value.get("profile").is_none_or(|v|v.is_null()||v.is_string()),"默认方案必须是字符串");ensure!(value.get("overlay").is_none_or(Value::is_boolean),"画面键位显示开关必须是布尔值");ensure!(value.get("click_markers").is_none_or(Value::is_boolean),"鼠标点击标识开关必须是布尔值");ensure!(value.get("close_to_tray").is_none_or(Value::is_boolean),"关闭最小化到托盘开关必须是布尔值");ensure!(value.get("overlay_opacity").is_none_or(|v|v.as_f64().is_some_and(|n|n.is_finite()&&(0.3..=1.0).contains(&n))),"悬浮层透明度必须位于 0.3..1.0");let video:VideoSettings=serde_json::from_value(value.get("video").cloned().unwrap_or(json!({})))?;video.validate()}
pub struct SettingsStore {pub path:PathBuf,values:Mutex<Value>}
impl SettingsStore {
    pub fn new(path:PathBuf)->Self{Self{path,values:Mutex::new(json!({}))}}
    pub fn load(&self)->Result<Value>{let value=if self.path.exists(){serde_json::from_slice(&fs::read(&self.path)?)?}else{json!({})};validate_settings(&value)?;*self.values.lock().map_err(|_|anyhow!("设置锁异常"))?=value.clone();Ok(value)}
    pub fn update(&self,changes:Value)->Result<()> {let mut current=self.values.lock().map_err(|_|anyhow!("设置锁异常"))?;let mut next=current.clone();for (key,value) in changes.as_object().context("设置更新须为对象")?{next[key]=value.clone();}atomic_write_json(&self.path,&next,validate_settings,true)?;*current=next;Ok(())}
}
#[derive(Clone,Debug)]
pub struct ProfileSession {pub path:PathBuf,pub generation:u64,pub sequence:u64,pub revision:Option<String>}
struct SessionState {path:PathBuf,generation:u64,sequence:u64}
pub struct ProfileSessions {state:Mutex<SessionState>}
fn absolute(path:&Path)->Result<PathBuf>{Ok(if path.is_absolute(){path.to_path_buf()}else{env::current_dir()?.join(path)})}
impl ProfileSessions {
    pub fn new(path:&Path)->Result<Self>{Ok(Self{state:Mutex::new(SessionState{path:absolute(path)?,generation:0,sequence:0})})}
    pub fn activate(&self,path:&Path)->Result<()> {let mut s=self.state.lock().map_err(|_|anyhow!("配置会话锁异常"))?;s.path=absolute(path)?;s.generation+=1;s.sequence+=1;Ok(())}
    pub fn begin(&self)->Result<ProfileSession>{let mut s=self.state.lock().map_err(|_|anyhow!("配置会话锁异常"))?;let revision=revision(&s.path)?;s.sequence+=1;Ok(ProfileSession{path:s.path.clone(),generation:s.generation,sequence:s.sequence,revision})}
    pub fn current(&self,session:&ProfileSession)->bool{self.state.lock().is_ok_and(|s|s.path==session.path&&s.generation==session.generation&&s.sequence==session.sequence)}
    pub fn save(&self,session:&ProfileSession,profile:&Profile)->Result<()> {let s=self.state.lock().map_err(|_|anyhow!("配置会话锁异常"))?;ensure!(s.path==session.path&&s.generation==session.generation&&s.sequence==session.sequence,"方案或编辑窗口已变化，请重新打开编辑器后保存");save_profile(&session.path,profile,Some(&session.revision))}
}
pub fn app_dir()->PathBuf {static ROOT:OnceLock<PathBuf>=OnceLock::new();ROOT.get_or_init(||{let exe=env::current_exe().ok().and_then(|p|p.parent().map(Path::to_path_buf));if let Some(exe)=exe{if (exe.join("tools").is_dir()&&exe.join("profiles").is_dir())||IS_STANDALONE{return exe}}PathBuf::from(env!("CARGO_MANIFEST_DIR"))}).clone()}
fn check_writable(path:&Path)->Result<()> {fs::create_dir_all(path)?;let mut file=tempfile::Builder::new().prefix(".pccv1-write-").tempfile_in(path)?;file.write_all(b"pccv1")?;file.flush()?;Ok(())}
pub fn prepare_data_dir(app:&Path,packaged:bool)->Result<PathBuf>{
    let candidates=if let Some(path)=env::var_os("USBMAPPER_DATA_DIR").filter(|v|!v.is_empty()){let s=path.to_string_lossy();let path=if let Some(rest)=s.strip_prefix("~\\").or_else(||s.strip_prefix("~/")){PathBuf::from(env::var_os("USERPROFILE").unwrap_or_default()).join(rest)}else{PathBuf::from(path)};vec![path]}else if packaged{let local=env::var_os("LOCALAPPDATA").map(PathBuf::from).unwrap_or_else(||PathBuf::from(env::var_os("USERPROFILE").unwrap_or_default()).join("AppData/Local"));let mut p=vec![local.join("pccv1"),app.join("user-data")];if let Some(roaming)=env::var_os("APPDATA"){p.push(PathBuf::from(roaming).join("pccv1"));}p}else{vec![app.join("user-data")]};
    let mut failures=vec![];let mut seen=std::collections::BTreeSet::new();
    for candidate in candidates{let candidate=absolute(&candidate)?;if !seen.insert(candidate.clone()){continue}let check=[candidate.clone(),candidate.join("profiles"),candidate.join("adb-tmp")].iter().try_for_each(|p|check_writable(p));match check{Ok(())=>return Ok(candidate),Err(e)=>failures.push(format!("{}: {e:#}",candidate.display()))}}
    anyhow::bail!("应用数据目录写入失败。请将程序解压到可写目录，或设置 USBMAPPER_DATA_DIR。\n{}",failures.join("\n"))
}
pub fn seed_data(app:&Path,data:&Path)->Result<()> {
    let migrate_finger_toggle=!data.join(".finger-toggle-migration-v1").exists();
    if absolute(&app.join("user-data"))?!=absolute(data)? {
        let settings=app.join("user-data/settings.json");
        if settings.is_file()&&!data.join("settings.json").exists(){fs::copy(settings,data.join("settings.json"))?;}
        let user_profiles=app.join("user-data/profiles");
        if user_profiles.is_dir(){
            for entry in fs::read_dir(user_profiles)?{
                let path=entry?.path();
                if path.extension().is_some_and(|e|e.eq_ignore_ascii_case("json"))&&!path.file_name().unwrap_or_default().to_string_lossy().contains(".before-"){
                    let target=data.join("profiles").join(path.file_name().unwrap());
                    if !target.exists(){fs::copy(&path,&target)?;}else if migrate_finger_toggle{migrate_missing_finger_toggle(&path,&target)?;}}
            }
        }
    }
    let template_profiles=app.join("profiles");
    let dst=data.join("profiles");
    fs::create_dir_all(&dst)?;
    if template_profiles.is_dir(){
        for entry in fs::read_dir(template_profiles)?{
            let path=entry?.path();
            if path.extension().is_some_and(|e|e.eq_ignore_ascii_case("json")){
                let target=dst.join(path.file_name().unwrap());
                if !target.exists(){fs::copy(path,target)?;}
            }
        }
    }
    const LEGACY_MOBA_V114_HASHES: &[&str] = &[
        "959010a7fdedfa60995df5f482886044cd45dd2dd9a478fb03e0b471361c8d3c",
        "539ecb7d784dda5f870f407320a1b532802a4f7c30888dd7a16df554e5bf5646",
    ];
    for (name, content) in [("default.json", DEFAULT_PROFILE_JSON), ("desktop.json", DESKTOP_PROFILE_JSON), ("moba_hok.json", MOBA_HOK_PROFILE_JSON)] {
        let target = dst.join(name);
        if !target.exists() {
            fs::write(&target, content)?;
        } else if name == "moba_hok.json" {
            // Seamlessly upgrade untouched v1.1.4 MOBA template to left-click attack + 0ms joystick.
            if let Ok(Some(hash)) = revision(&target) {
                if LEGACY_MOBA_V114_HASHES.contains(&hash.as_str()) {
                    let _ = fs::write(&target, content);
                }
            }
        }
    }
    if migrate_finger_toggle {
        let source=app.join("profiles/default.json");
        let target=dst.join("default.json");
        if source.is_file()&&target.is_file(){migrate_missing_finger_toggle(&source,&target)?;}
        fs::write(data.join(".finger-toggle-migration-v1"),b"done\n")?;
    }
    Ok(())
}

fn migrate_missing_finger_toggle(source:&Path,target:&Path)->Result<()> {
    let Ok(source)=Profile::load(source) else{return Ok(())};
    let Some(key)=source.finger_toggle_key else{return Ok(())};
    let Ok(current)=Profile::load(target) else{return Ok(())};
    if current.finger_toggle_key.is_some(){return Ok(())}
    let mut value=current.value.clone();
    value["finger_toggle_key"]=json!(key);
    let Ok(migrated)=Profile::compile(value) else{return Ok(())};
    save_profile(target,&migrated,None)
}

#[derive(Clone,Debug)]
pub struct ProfileEntry {pub path:PathBuf,pub file_name:String,pub display_name:String}

fn read_display_name(path:&Path)->Option<String>{
    let value:Value=serde_json::from_slice(&fs::read(path).ok()?).ok()?;
    let name=value.get("name")?.as_str()?.trim();
    (!name.is_empty()).then(||name.to_owned())
}

pub fn scan_profiles(data:&Path,active_path:&Path,active:&Profile)->Vec<ProfileEntry>{
    let dir=data.join("profiles");
    let mut entries=Vec::new();
    if let Ok(items)=fs::read_dir(&dir){
        for item in items.flatten(){
            let path=item.path();
            if !path.is_file()||!path.extension().is_some_and(|e|e.eq_ignore_ascii_case("json")){continue}
            let file_name=path.file_name().and_then(|s|s.to_str()).unwrap_or("profile.json").to_owned();
            let display_name=read_display_name(&path).unwrap_or_else(||path.file_stem().and_then(|s|s.to_str()).unwrap_or(&file_name).to_owned());
            entries.push(ProfileEntry{path,file_name,display_name});
        }
    }
    entries.sort_by(|a,b|{
        let a_def=a.file_name.eq_ignore_ascii_case("default.json");
        let b_def=b.file_name.eq_ignore_ascii_case("default.json");
        b_def.cmp(&a_def).then_with(||a.file_name.to_lowercase().cmp(&b.file_name.to_lowercase()))
    });
    let active_abs=absolute(active_path).unwrap_or_else(|_|active_path.to_path_buf());
    if !entries.iter().any(|e|absolute(&e.path).unwrap_or_else(|_|e.path.clone())==active_abs){
        let file_name=active_abs.file_name().and_then(|s|s.to_str()).unwrap_or("custom.json").to_owned();
        entries.insert(0,ProfileEntry{path:active_abs,file_name,display_name:active.name().to_owned()});
    }
    entries
}

pub fn sanitize_profile_stem(name:&str)->String{
    let cleaned:String=name.trim().chars().map(|c|if c.is_control()||matches!(c,'\\'|'/'|':'|'*'|'?'|'"'|'<'|'>'|'|'){'_'}else{c}).collect();
    let trimmed=cleaned.trim_matches([' ','.']);
    if trimmed.is_empty(){"profile".into()}else{trimmed.into()}
}

pub fn profile_setting_value(data:&Path,path:&Path)->String{
    let profiles_dir=absolute(&data.join("profiles")).unwrap_or_else(|_|data.join("profiles"));
    let target=absolute(path).unwrap_or_else(|_|path.to_path_buf());
    if target.parent()==Some(profiles_dir.as_path()){
        target.file_name().and_then(|s|s.to_str()).map(str::to_owned).unwrap_or_else(||target.to_string_lossy().into_owned())
    }else{target.to_string_lossy().into_owned()}
}

pub fn resolve_saved_profile(data:&Path,saved:&str)->PathBuf{
    let p=PathBuf::from(saved);
    if p.is_absolute(){p}else{data.join("profiles").join(p)}
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sanitize_and_validate_profile_setting() {
        assert_eq!(sanitize_profile_stem("和平精英"), "和平精英");
        assert_eq!(sanitize_profile_stem("Delta/Force:1*"), "Delta_Force_1_");
        assert_eq!(sanitize_profile_stem("  ... "), "profile");
        validate_settings(&json!({"profile": "和平精英.json", "serial": null})).unwrap();
        assert!(validate_settings(&json!({"profile": 123})).is_err());
    }
}
