//! USB enumeration never opens devices or claims interfaces.
use std::{collections::BTreeSet,path::Path,ptr::{null,null_mut}};
use libloading::Library;
use windows_sys::Win32::System::Registry::*;
#[derive(Clone,Debug,serde::Serialize)]
pub struct UsbLink {pub vid:u16,pub pid:u16,pub bcd_usb:u16,pub speed:i32,pub bus:u8,pub address:u8}
impl UsbLink {
    pub fn speed_label(&self)->String{match self.speed{0=>"未知".into(),1=>"Low-Speed（1.5 Mbps）".into(),2=>"Full-Speed（12 Mbps）".into(),3=>"High-Speed（480 Mbps，USB 2.0）".into(),4=>"SuperSpeed（5 Gbps）".into(),5=>"SuperSpeed+（10 Gbps）".into(),6=>"SuperSpeed+ x2（20 Gbps）".into(),n=>format!("未知（speed_code={n}）")}}
    pub fn summary(&self)->String{format!("USB总线设备（未关联ADB序列号）：bus={} address={} VID={:04x} PID={:04x}；描述符USB {:x}.{:02x}；协商速度 {}",self.bus,self.address,self.vid,self.pid,self.bcd_usb>>8,self.bcd_usb&255,self.speed_label())}
}
#[repr(C)]#[derive(Default)]
struct Descriptor {length:u8,kind:u8,bcd_usb:u16,class:u8,subclass:u8,protocol:u8,max_packet:u8,vid:u16,pid:u16,bcd_device:u16,manufacturer:u8,product:u8,serial:u8,configurations:u8}
struct Key(HKEY);impl Drop for Key{fn drop(&mut self){unsafe{RegCloseKey(self.0);}}}
fn wide(s:&str)->Vec<u16>{s.encode_utf16().chain(Some(0)).collect()}
fn open(parent:HKEY,name:&str)->Option<Key>{let mut key=null_mut();if unsafe{RegOpenKeyExW(parent,wide(name).as_ptr(),0,KEY_READ,&mut key)}==0{Some(Key(key))}else{None}}
fn key_names(key:HKEY)->Option<Vec<String>>{let mut result=vec![];for index in 0..100000 {let mut buffer=vec![0u16;1024];let mut size=buffer.len() as u32;let status=unsafe{RegEnumKeyExW(key,index,buffer.as_mut_ptr(),&mut size,null(),null_mut(),null_mut(),null_mut())};if status==259{return Some(result)}if status!=0{return None}result.push(String::from_utf16_lossy(&buffer[..size as usize]));}None}
pub fn registry_ids(serial:&str)->BTreeSet<(u16,u16)>{if serial.is_empty()||serial.contains(['\\','/','\0']){return BTreeSet::new()}let collect=||{let root=open(HKEY_LOCAL_MACHINE,r"SYSTEM\CurrentControlSet\Enum\USB")?;let identity=regex::Regex::new(r"(?i)^VID_([0-9a-f]{4})&PID_([0-9a-f]{4})$").ok()?;let mut ids=BTreeSet::new();for name in key_names(root.0)?{let Some(c)=identity.captures(&name)else{continue};let device=open(root.0,&name)?;if key_names(device.0)?.iter().any(|name|name.eq_ignore_ascii_case(serial)){ids.insert((u16::from_str_radix(&c[1],16).ok()?,u16::from_str_radix(&c[2],16).ok()?));}}Some(ids)};collect().unwrap_or_default()}
pub fn enumerate(library:&Path)->Vec<UsbLink>{
    if !library.is_absolute()||!library.is_file(){return vec![]}
    unsafe fn collect(library:&Path)->Option<Vec<UsbLink>>{unsafe{
        let library=Library::new(library).ok()?;
        let init=library.get::<unsafe extern "C" fn(*mut *mut std::ffi::c_void)->i32>(b"libusb_init\0").ok()?;
        let get=library.get::<unsafe extern "C" fn(*mut std::ffi::c_void,*mut *mut *mut std::ffi::c_void)->isize>(b"libusb_get_device_list\0").ok()?;
        let descriptor=library.get::<unsafe extern "C" fn(*mut std::ffi::c_void,*mut Descriptor)->i32>(b"libusb_get_device_descriptor\0").ok()?;
        let speed=library.get::<unsafe extern "C" fn(*mut std::ffi::c_void)->i32>(b"libusb_get_device_speed\0").ok()?;
        let bus=library.get::<unsafe extern "C" fn(*mut std::ffi::c_void)->u8>(b"libusb_get_bus_number\0").ok()?;
        let address=library.get::<unsafe extern "C" fn(*mut std::ffi::c_void)->u8>(b"libusb_get_device_address\0").ok()?;
        let free=library.get::<unsafe extern "C" fn(*mut *mut std::ffi::c_void,i32)>(b"libusb_free_device_list\0").ok()?;
        let exit=library.get::<unsafe extern "C" fn(*mut std::ffi::c_void)>(b"libusb_exit\0").ok()?;
        let mut context=null_mut();if init(&mut context)!=0{return None}let mut devices=null_mut();let count=get(context,&mut devices);let mut result=vec![];
        if (0..=65536).contains(&count)&&(count==0||!devices.is_null()){for index in 0..count {let device=*devices.offset(index);if device.is_null(){continue}let mut d=Descriptor::default();if descriptor(device,&mut d)==0{result.push(UsbLink{vid:d.vid,pid:d.pid,bcd_usb:d.bcd_usb,speed:speed(device),bus:bus(device),address:address(device)});}}}
        if !devices.is_null(){free(devices,1);}exit(context);Some(result)
    }}unsafe{collect(library)}.unwrap_or_default()
}
pub fn find_link(library:&Path,serial:&str)->Option<UsbLink>{let ids=registry_ids(serial);if ids.is_empty(){return None}let mut matches=enumerate(library).into_iter().filter(|d|ids.contains(&(d.vid,d.pid)));let first=matches.next()?;if matches.next().is_some(){None}else{Some(first)}}
