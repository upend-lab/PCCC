use serde::{Deserialize,Serialize};
#[derive(Clone,Copy,Debug,PartialEq,Eq,Deserialize,Serialize)]
#[serde(rename_all="lowercase")]
pub enum Action {Down,Move,Up}
#[derive(Clone,Debug,PartialEq,Deserialize,Serialize)]
#[serde(tag="type",rename_all="lowercase")]
pub enum Event {Touch{action:Action,pointer_id:u64,x:f64,y:f64},Key{keycode:u32,down:bool},DisplayPower{on:bool}}
impl Event {pub fn is_move(&self)->bool{matches!(self,Self::Touch{action:Action::Move,..})}}
