use anyhow::{Result,ensure};
use serde::{Deserialize,Serialize};
use serde_json::Value;

#[derive(Clone,Debug,Deserialize,Serialize)]
#[serde(deny_unknown_fields)]
pub struct DesktopAlignment {pub game:String,pub reference_sensitivity:f64,pub reference_cm360:f64,pub target_sensitivity:f64,pub project_cm360:f64,pub base_x:f64,pub base_y:f64}
impl DesktopAlignment {
    pub fn target_cm360(&self)->f64{self.reference_cm360*(self.reference_sensitivity/self.target_sensitivity)}
    pub fn gains(&self)->[f64;2]{let factor=self.project_cm360/self.target_cm360();[self.base_x*factor,self.base_y*factor]}
    pub fn validate(&self)->Result<()> {ensure!(["delta_force","custom"].contains(&self.game.as_str()),"请选择三角洲行动或自定义端游");for value in [self.reference_sensitivity,self.reference_cm360,self.target_sensitivity,self.project_cm360]{ensure!(value.is_finite()&&value>0.&&value<=1e9,"校准参数须为有限正数且不超过 1e9");}for value in [self.base_x,self.base_y]{ensure!(value.is_finite()&&(1e-12..=1.).contains(&value),"基准系数须为 1e-12..1");}ensure!(self.target_cm360().is_finite()&&self.target_cm360()>0.,"换算超出范围");for value in self.gains(){ensure!(value.is_finite()&&(1e-12..=1.).contains(&value),"换算系数须为 1e-12..1");}Ok(())}
    pub fn apply(&self,mouse:&mut Value)->Result<()> {self.validate()?;let [x,y]=self.gains();mouse["sensitivity"]=x.into();mouse["sensitivity_x"]=x.into();mouse["sensitivity_y"]=y.into();mouse["desktop_alignment"]=serde_json::to_value(self)?;Ok(())}
    pub fn active(mouse:&Value)->Result<Option<Self>> {let Some(value)=mouse.get("desktop_alignment")else{return Ok(None)};let result:Self=serde_json::from_value(value.clone())?;result.validate()?;for (key,expected) in ["sensitivity_x","sensitivity_y"].into_iter().zip(result.gains()){let actual=mouse.get(key).or_else(||mouse.get("sensitivity")).and_then(Value::as_f64).unwrap_or(0.0003);if (actual-expected).abs()>1e-15_f64.max(1e-9*actual.abs().max(expected.abs())){return Ok(None)}}Ok(Some(result))}
}
