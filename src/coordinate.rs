use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct CoordinateMapper {
    pub device_size: [u32; 2],
    pub video_size: [u32; 2],
    #[serde(default)]
    pub rotation: u16,
    #[serde(default)]
    pub crop: Option<[u32; 4]>,
}

impl CoordinateMapper {
    pub fn new(device_size: [u32; 2], video_size: [u32; 2]) -> Result<Self> {
        let result = Self { device_size, video_size, rotation: 0, crop: None };
        result.validate()?;
        Ok(result)
    }
    pub fn validate(&self) -> Result<()> {
        ensure!(self.device_size.iter().chain(&self.video_size).all(|n| *n > 0), "显示尺寸必须为正整数");
        ensure!([0,90,180,270].contains(&self.rotation), "旋转须为 0/90/180/270");
        if let Some([left,top,width,height]) = self.crop {
            ensure!(width > 0 && height > 0 && u64::from(left)+u64::from(width) <= u64::from(self.device_size[0]) && u64::from(top)+u64::from(height) <= u64::from(self.device_size[1]), "裁剪超出设备范围");
        }
        Ok(())
    }
    pub fn content_rect(&self, width: f64, height: f64) -> Result<[f64;4]> {
        ensure!(width.is_finite() && height.is_finite() && width>0. && height>0., "客户区尺寸无效");
        let scale = (width / self.video_size[0] as f64).min(height / self.video_size[1] as f64);
        let w = self.video_size[0] as f64 * scale;
        let h = self.video_size[1] as f64 * scale;
        Ok([(width-w)/2., (height-h)/2., w, h])
    }
    pub fn client_to_device(&self, x:f64,y:f64,width:f64,height:f64) -> Result<Option<[f64;2]>> {
        ensure!(x.is_finite() && y.is_finite(), "坐标必须为有限数值");
        let [left,top,w,h] = self.content_rect(width,height)?;
        if x<left || x>left+w || y<top || y>top+h {return Ok(None)}
        Ok(Some(self.video_to_device((x-left)/w,(y-top)/h)?))
    }
    pub fn video_to_device(&self,x:f64,y:f64)->Result<[f64;2]> {
        ensure!(x.is_finite() && y.is_finite(), "坐标必须为有限数值");
        let (mut x,mut y)=(x.clamp(0.,1.),y.clamp(0.,1.));
        (x,y)=match self.rotation {90=>(y,1.-x),180=>(1.-x,1.-y),270=>(1.-y,x),_=>(x,y)};
        if let Some([left,top,w,h])=self.crop {
            let [dw,dh]=self.device_size;
            x=if dw>1 {(left as f64+x*(w-1) as f64)/(dw-1) as f64}else{0.};
            y=if dh>1 {(top as f64+y*(h-1) as f64)/(dh-1) as f64}else{0.};
        }
        Ok([x,y])
    }
    pub fn device_pixels(&self,x:f64,y:f64)->Result<[u32;2]> {
        ensure!(x.is_finite() && y.is_finite(), "坐标必须为有限数值");
        // Python's round uses ties-to-even, including exactly half-pixel coordinates.
        Ok([(x.clamp(0.,1.)*(self.device_size[0]-1) as f64).round_ties_even() as u32,(y.clamp(0.,1.)*(self.device_size[1]-1) as f64).round_ties_even() as u32])
    }
}
