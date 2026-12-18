use anyhow::Result;
use eframe::egui::{self,Color32,FontId,Pos2,Rect,Sense,Stroke,Vec2};
use serde_json::{Value,json};
use crate::{editor_model::{self,History},profile::{BindingKind,HoldMode,Profile,RadialSettings,normalize_key},storage::ProfileSession};
const BLUE:Color32=Color32::from_rgb(50,100,239);const GREEN:Color32=Color32::from_rgb(20,133,104);const RED:Color32=Color32::from_rgb(214,79,95);const CYAN:Color32=Color32::from_rgb(14,165,233);const YELLOW:Color32=Color32::from_rgb(220,165,35);
pub fn number(ui:&mut egui::Ui,label:&str,value:&mut Value,key:&str,default:f64,speed:f64)->bool{let mut n=value.get(key).and_then(Value::as_f64).unwrap_or(default);let changed=ui.horizontal(|ui|{ui.label(label);ui.add(egui::DragValue::new(&mut n).speed(speed).max_decimals(9)).changed()}).inner;if changed{value[key]=json!(n);}changed}
pub fn boolean(ui:&mut egui::Ui,label:&str,value:&mut Value,key:&str,default:bool)->bool{let mut b=value.get(key).and_then(Value::as_bool).unwrap_or(default);let changed=ui.checkbox(&mut b,label).changed();if changed{value[key]=json!(b);}changed}
pub fn text(ui:&mut egui::Ui,label:&str,value:&mut Value,key:&str,default:&str){let mut s=value.get(key).and_then(Value::as_str).unwrap_or(default).to_owned();ui.horizontal(|ui|{ui.label(label);if ui.text_edit_singleline(&mut s).changed(){value[key]=s.into();}});}
fn choice(ui:&mut egui::Ui,label:&str,current:&mut String,items:&[(&str,&str)]){egui::ComboBox::from_label(label).selected_text(items.iter().find(|(k,_)|*k==current).map_or(current.as_str(),|(_,label)|label)).show_ui(ui,|ui|{for (key,label) in items{ui.selectable_value(current,(*key).into(),*label);}});}
const RADIAL_HINT: &str = "短按使用当前药品。长按后移动鼠标，将按钮处按住的同一个触点拖到药品，再松开原键完成选择。";

fn radial_properties(ui: &mut egui::Ui, form: &mut Value) {
    let mut settings: RadialSettings = serde_json::from_value(form["radial"].clone()).unwrap_or_default();
    ui.small(RADIAL_HINT);
    ui.horizontal(|ui| {
        ui.label("轮盘弹出延迟");
        ui.add(egui::DragValue::new(&mut settings.delay_ms).range(0.0..=2000.0).speed(5.).suffix(" ms"));
    });
    ui.horizontal(|ui| {
        ui.label("轮盘半径");
        ui.add(egui::DragValue::new(&mut settings.radius).range(0.01..=0.5).speed(0.005).suffix(" 屏高"));
    });
    ui.horizontal(|ui| {
        ui.label("鼠标满程");
        ui.add(egui::DragValue::new(&mut settings.mouse_distance).range(5.0..=2000.0).speed(2.).suffix(" 计数"));
    });
    ui.small("按下时在映射点触屏；移动满程距离会把同一触点拖到轮盘外缘。延迟按游戏弹出时间调整，半径按轮盘大小调整。");
    form["radial"] = json!(settings);
}

#[derive(Clone)]
enum Drag {Binding(String),Endpoint(String),Origin,Bounds(usize),NewBounds([f64;2]),MobaHero,MobaJoystick,MobaCancel}
struct AddBinding {name:String,kind:String,direction:String,capturing:bool,pressed:std::collections::BTreeSet<u32>,replace:Option<String>,finger_toggle:bool}
pub struct EditorWindow {
    pub open:bool,pub session:ProfileSession,pub profile:Profile,pub status:String,
    texture:egui::TextureHandle,size:[u32;2],history:History,selected:Option<String>,tab:usize,form:Value,form_identity:String,
    zoom:f32,drag:Option<Drag>,drag_before:Option<Profile>,placement:u8,add:Option<AddBinding>,pixels:bool,raw_json:String,
}
impl EditorWindow {
    pub fn new(ctx:&egui::Context,session:ProfileSession,profile:Profile,png:&[u8])->Result<Self>{let image=image::load_from_memory(png)?.into_rgba8();let size=[image.width(),image.height()];let texture=ctx.load_texture(format!("screenshot-{}",session.sequence),egui::ColorImage::from_rgba_unmultiplied([size[0] as usize,size[1] as usize],image.as_raw()),egui::TextureOptions::LINEAR);Ok(Self{open:true,session,profile,status:"拖动按键调整位置；右键删除，保存后生效。".into(),texture,size,history:History::default(),selected:None,tab:0,form:json!({}),form_identity:String::new(),zoom:1.,drag:None,drag_before:None,placement:0,add:None,pixels:false,raw_json:String::new()})}
    fn commit(&mut self,result:Result<Profile>){match result{Ok(profile)=>{self.history.record(&self.profile,&profile);self.profile=profile;self.form_identity.clear();self.status="已修改，点击保存到配置后生效".into();},Err(error)=>self.status=format!("{error:#}")}}
    pub fn show(&mut self,ctx:&egui::Context,busy:bool)->Option<Profile>{let mut save=None;let title=format!("按键编辑器 · {}",self.profile.name());let id=egui::ViewportId::from_hash_of(("editor",self.session.sequence));ctx.show_viewport_immediate(id,egui::ViewportBuilder::default().with_title(title).with_inner_size([1200.,780.]).with_min_inner_size([760.,540.]),|ui,_|{if ui.input(|i|i.viewport().close_requested()){self.open=false;}save=self.contents(ui,busy);});save}
    pub fn contents(&mut self,ui:&mut egui::Ui,busy:bool)->Option<Profile>{let mut save=None;let ctx=ui.ctx().clone();
        if self.add.as_ref().is_none_or(|add|!add.capturing){if ctx.input_mut(|i|i.consume_key(egui::Modifiers::CTRL,egui::Key::Z)){if let Some(profile)=self.history.undo(&self.profile){self.profile=profile;self.form_identity.clear();}}if ctx.input_mut(|i|i.consume_key(egui::Modifiers::CTRL,egui::Key::Y)){if let Some(profile)=self.history.redo(&self.profile){self.profile=profile;self.form_identity.clear();}}}
        egui::Panel::top(("editor-toolbar",self.session.sequence)).show(ui,|ui|{ui.horizontal_wrapped(|ui|{ui.heading("按键编辑器");ui.label(format!("{} × {}",self.size[0],self.size[1]));if ui.button("＋ 按键").clicked(){self.add=Some(AddBinding{name:String::new(),kind:"tap".into(),direction:String::new(),capturing:false,pressed:Default::default(),replace:None,finger_toggle:false});}if ui.button("撤销 Ctrl+Z").clicked(){if let Some(p)=self.history.undo(&self.profile){self.profile=p;self.form_identity.clear();}}if ui.button("重做 Ctrl+Y").clicked(){if let Some(p)=self.history.redo(&self.profile){self.profile=p;self.form_identity.clear();}}if !self.profile.is_moba(){if ui.button("移动视角起点").clicked(){self.placement=1;self.status="点击截图放置视角起点".into();}if ui.button("绘制视角范围").clicked(){self.placement=2;self.status="在截图上拖动绘制视角范围".into();}if ui.button("取消放置").clicked(){self.placement=0;}}ui.add(egui::Slider::new(&mut self.zoom,0.5..=3.).text("缩放"));});});
        egui::Panel::bottom(("editor-bottom",self.session.sequence)).show(ui,|ui|{ui.horizontal_wrapped(|ui|{ui.label(&self.status);ui.with_layout(egui::Layout::right_to_left(egui::Align::Center),|ui|{if ui.add_enabled(!busy,egui::Button::new("保存到配置").fill(BLUE)).clicked(){save=Some(self.profile.clone());}if ui.button("取消").clicked(){self.open=false;}});});});
        egui::Panel::right(("editor-properties",self.session.sequence)).resizable(true).default_size(310.).show(ui,|ui|{egui::ScrollArea::vertical().show(ui,|ui|self.properties(ui));});
        egui::CentralPanel::default().show(ui,|ui|{egui::ScrollArea::both().show(ui,|ui|self.canvas(ui));});
        self.add_dialog(&ctx);save
    }
    fn properties(&mut self,ui:&mut egui::Ui){ui.horizontal(|ui|{for (i,label) in ["按键","摇杆","视角","MOBA","模式键"].iter().enumerate(){if ui.selectable_label(self.tab==i,*label).clicked(){self.tab=i;self.form_identity.clear();}}});ui.separator();
        let identity=format!("{}:{}",self.tab,self.selected.as_deref().unwrap_or(""));if self.form_identity!=identity{self.form=match self.tab{0=>self.selected.as_ref().map(|k|self.profile.value["bindings"][k].clone()).unwrap_or(json!({})),1=>{let [x,y,rx,ry]=editor_model::joystick_geometry(&self.profile).unwrap_or([0.5,0.5,0.1,0.1]);json!({"x":x,"y":y,"radius_x":rx,"radius_y":ry,"options":self.profile.value["joystick_options"].clone()})},2=>self.profile.value["mouse"].clone(),3=>serde_json::to_value(self.profile.moba.clone().unwrap_or_default()).unwrap_or(json!({})),_=>json!({"finger_toggle_key":self.profile.finger_toggle_key,"panel_assist":self.profile.value["panel_assist"]})};self.form_identity=identity;}
        if self.tab == 0 { ui.small("捕获按键后选择它的功能：点击、长按、打药轮盘或摇杆。");ui.separator(); }
        match self.tab {
            0=>{let Some(key)=self.selected.clone()else{ui.label("在截图上点击一个按键，或添加新按键。");return};if !self.profile.bindings.contains_key(&key){if self.placement==3{ui.label("点击截图中的游戏按钮放置此按键。");}else{self.selected=None;}return}ui.heading(&key);let kind=self.profile.bindings[&key].kind.clone();
                if ui.button("重新捕获按键").clicked(){let kind=if kind=="joystick"{"joystick".into()}else if self.profile.bindings[&key].hold_mode==HoldMode::Radial{"hold_radial".into()}else{kind.clone()};let direction=editor_model::joystick_keys(&self.profile).iter().find_map(|candidate|{if candidate!=&key{return None}let b=&self.profile.bindings[candidate];let dx=b.to_x-b.x;let dy=b.to_y-b.y;Some(if dy<0.{"up"}else if dx<0.{"left"}else if dy>0.{"down"}else{"right"}.into())}).unwrap_or_default();let mut pressed=Default::default();crate::win_input::prime_capture(&mut pressed);self.add=Some(AddBinding{name:key.clone(),kind,direction,capturing:true,pressed,replace:Some(key.clone()),finger_toggle:false});}
                if kind=="joystick"{ui.label("摇杆方向端点");let b=&self.profile.bindings[&key];number(ui,"端点 X",&mut self.form,"to_x",b.to_x,0.001);number(ui,"端点 Y",&mut self.form,"to_y",b.to_y,0.001);ui.small("摇杆触点会自动微动，频率每次按下随机 1–14 Hz。");let mut name=self.form["new_name"].as_str().unwrap_or(&key).to_owned();ui.horizontal(|ui|{ui.label("重绑按键");if ui.text_edit_singleline(&mut name).changed(){self.form["new_name"]=name.clone().into();}});let mut direction=self.form["direction"].as_str().unwrap_or("").to_owned();choice(ui,"方向",&mut direction,&[("","保留当前端点"),("up","上"),("left","左"),("down","下"),("right","右")]);self.form["direction"]=direction.clone().into();
                    if ui.button("应用方向 / 绑定").clicked(){let result=if direction.is_empty(){let mut profile=self.profile.value.clone();profile["bindings"][&key]["to_x"]=self.form["to_x"].clone();profile["bindings"][&key]["to_y"]=self.form["to_y"].clone();Profile::compile(profile).and_then(|p|editor_model::with_direction(&p,&key,None,&name))}else{editor_model::with_direction(&self.profile,&key,Some(&direction),&name)};if result.is_ok(){self.selected=Some(name);}self.commit(result);}
                }else{let mut selected=if self.form["kind"]=="hold"&&self.form["hold_mode"]=="radial"{BindingKind::HoldRadial}else{BindingKind::from_str(self.form["kind"].as_str().unwrap_or("tap")).unwrap_or_default()};ui.horizontal_wrapped(|ui|{ui.label("按键功能");for option in BindingKind::ALL.into_iter().filter(|k|*k!=BindingKind::Joystick){ui.selectable_value(&mut selected,option,option.label());}});let kind=if selected==BindingKind::HoldRadial{"hold"}else{selected.as_str()};self.form["kind"]=kind.into();self.form["hold_mode"]=if selected==BindingKind::HoldRadial{"radial".into()}else{"hold".into()};number(ui,"横坐标 X",&mut self.form,"x",0.5,0.001);number(ui,"纵坐标 Y",&mut self.form,"y",0.5,0.001);
                    if selected==BindingKind::Hold{ui.small(HoldMode::Hold.hint());}
                    if selected==BindingKind::HoldRadial {
                        radial_properties(ui, &mut self.form);ui.small("轮盘触点会自动微动，频率每次按下随机 1–14 Hz。");
                    } else {
                        number(ui,"微动幅度",&mut self.form,"jitter",0.0025,0.0001);ui.label("频率：每次触发随机 1–14 Hz");number(ui,"点击持续 ms",&mut self.form,"tap_ms",self.profile.motion.tap_ms,1.);
                    }
                    let mut binding = self.form.clone();
                    if selected != BindingKind::HoldRadial { binding.as_object_mut().unwrap().remove("radial"); }
                    if selected == BindingKind::Tap { binding.as_object_mut().unwrap().remove("hold_mode"); }
                    if ui.button("应用按键属性").clicked() { self.commit(self.profile.set_binding(&key, binding)); }
                }
                if ui.button("删除按键 / 摇杆组").clicked(){let result=self.profile.remove_binding(&key);if result.is_ok(){self.selected=None;}self.commit(result);}
            }
            1=>{ui.heading("摇杆位置与行为");if editor_model::joystick_geometry(&self.profile).is_none(){ui.label("请先添加摇杆方向。");return}ui.checkbox(&mut self.pixels,"以截图像素显示坐标");for(key,label,factor)in[("x","中心 X",self.size[0]),("y","中心 Y",self.size[1]),("radius_x","水平半径",self.size[0]),("radius_y","垂直半径",self.size[1])]{let factor=if self.pixels{factor as f64}else{1.};let mut n=self.form[key].as_f64().unwrap_or(0.)*factor;ui.horizontal(|ui|{ui.label(label);if ui.add(egui::DragValue::new(&mut n).speed(if self.pixels{1.}else{0.001})).changed(){self.form[key]=(n/factor).into();}});}
                let options=&mut self.form["options"];let mut opposite=options["opposite"].as_str().unwrap_or("cancel").to_owned();choice(ui,"反向按键",&mut opposite,&[("cancel","互相抵消"),("last","后按优先")]);options["opposite"]=opposite.into();
                for (field,title,key,scale) in [("radius_modifier","扩大摇杆修饰键","LSHIFT",1.8),("walk_modifier","慢走修饰键","RSHIFT",0.4)]{let mut enabled=options.get(field).is_some();if ui.checkbox(&mut enabled,title).changed(){if enabled{options[field]=json!({"key":key,"scale":scale});}else{options.as_object_mut().unwrap().remove(field);}}if enabled{text(ui,"按键",&mut options[field],"key",key);number(ui,"半径倍数",&mut options[field],"scale",scale,0.05);}}
                let mut sprint=options.get("auto_sprint").is_some();if ui.checkbox(&mut sprint,"自动奔跑").changed(){if sprint{options["auto_sprint"]=json!({"key":"W","delay":2.,"extra_y":0.06,"ramp":0.15,"forward_full":false});}else{options.as_object_mut().unwrap().remove("auto_sprint");}}if sprint{let s=&mut options["auto_sprint"];text(ui,"前进按键",s,"key","W");number(ui,"触发等待 秒",s,"delay",2.,0.05);number(ui,"向前增量",s,"extra_y",0.06,0.005);number(ui,"过渡 秒",s,"ramp",0.15,0.01);boolean(ui,"斜向保持向前幅度",s,"forward_full",false);}
                if ui.button("应用摇杆属性").clicked(){let result=editor_model::with_joystick_geometry(&self.profile,self.form["x"].as_f64().unwrap(),self.form["y"].as_f64().unwrap(),self.form["radius_x"].as_f64().unwrap(),self.form["radius_y"].as_f64().unwrap()).and_then(|p|p.with_value(|v|v["joystick_options"]=self.form["options"].clone()));self.commit(result);}
                if ui.button("和平精英奔跑摇杆预设").clicked(){self.commit(editor_model::peace_joystick(&self.profile));}
            }
            2=>{ui.heading("视角参数");for (field,label,count) in [("origin","落点",2),("bounds","范围 左/上/右/下",4)]{ui.label(label);ui.horizontal(|ui|{for i in 0..count{let mut n=self.form[field][i].as_f64().unwrap_or(0.);if ui.add(egui::DragValue::new(&mut n).speed(0.001).max_decimals(5)).changed(){self.form[field][i]=n.into();}}});}let sensitivity=self.profile.mouse.sensitivity;number(ui,"水平灵敏度",&mut self.form,"sensitivity_x",self.profile.mouse.sensitivity_x.unwrap_or(sensitivity),0.000001);number(ui,"垂直灵敏度",&mut self.form,"sensitivity_y",self.profile.mouse.sensitivity_y.unwrap_or(sensitivity),0.000001);number(ui,"边缘余量",&mut self.form,"edge_margin",0.,0.001);for (field,label,default)in[("look","鼠标控制视角",true),("look_lock","捕获并隐藏光标",true),("pointer_click","指针点击模式",false),("invert_x","水平反向",false),("invert_y","垂直反向",false)]{boolean(ui,label,&mut self.form,field,default);}if ui.button("应用视角属性").clicked(){self.commit(self.profile.with_value(|v|v["mouse"]=self.form.clone()));}}
            3=>{
                ui.heading("LOL / MOBA 控制");
                boolean(ui,"启用 LOL / MOBA 控制模式",&mut self.form,"enabled",false);
                ui.small("右键按住/单点移动，S 停止移动，指向技能随鼠标方向瞄准，左键自由点击界面与小地图。可在截图直接拖动「英雄」「右键移动」「取消」标记。");
                for (field,label) in [("hero_center","英雄中心 X / Y"),("joystick_center","右键移动摇杆中心 X / Y"),("joystick_radius","摇杆半径 水平 / 垂直"),("cancel_point","取消施法区 X / Y")]{
                    ui.label(label);
                    ui.horizontal(|ui|{for i in 0..2{let mut n=self.form[field][i].as_f64().unwrap_or(0.);if ui.add(egui::DragValue::new(&mut n).speed(0.001).max_decimals(4)).changed(){self.form[field][i]=n.into();}}});
                }
                number(ui,"单点行走秒数/屏高",&mut self.form,"move_sec_per_unit",1.65,0.05);
                ui.small("设为 0 则仅按住右键移动；> 0 支持单点右键估算行走并自动停步。");
                number(ui,"英雄脚下死区",&mut self.form,"deadzone",0.025,0.002);
                text(ui,"停止移动键",&mut self.form,"stop_key","S");
                boolean(ui,"限制光标在窗口内（保持可见）",&mut self.form,"clip_cursor",true);
                if ui.button("应用 MOBA 属性").clicked(){self.commit(editor_model::with_moba(&self.profile,self.form.clone()));}
            }
            _=>{
                ui.heading("自由触控开关键");
                ui.small("捕获一个键盘键或鼠标按键，捕获运行时按它即可切换自由触控。此键不能同时分配给其他映射。");
                let current=self.profile.finger_toggle_key.clone().unwrap_or_else(||"未设置".into());
                let has_key=self.profile.finger_toggle_key.is_some();
                ui.horizontal(|ui|{
                    ui.label("当前开关键");
                    ui.monospace(current);
                    if ui.button("捕获开关键").clicked(){
                        let mut pressed=Default::default();
                        crate::win_input::prime_capture(&mut pressed);
                        self.add=Some(AddBinding{name:String::new(),kind:String::new(),direction:String::new(),capturing:true,pressed,replace:None,finger_toggle:true});
                    }
                    if has_key&&ui.button("清除").clicked(){self.commit(editor_model::set_finger_toggle_key(&self.profile,None));}
                });
                ui.small("开关只在投屏窗口处于前台且键鼠捕获已开启时生效。");
                ui.separator();
                ui.heading("背包 / 地图自动手指模式");
                boolean(ui, "启用背包 / 地图识别辅助", &mut self.form["panel_assist"], "enabled", true);
                text(ui, "背包打开键", &mut self.form["panel_assist"], "backpack_key", "TAB");
                text(ui, "地图打开键", &mut self.form["panel_assist"], "map_key", "M");
                ui.small("默认 Tab 打开背包、M 打开地图，并自动进入手指模式。对应打开键或 Esc 点击识别到的关闭按钮，确认界面消失后恢复原控制模式。");
                ui.small("打开键需要对应的「点击」映射；请在「按键」页调整按钮坐标。打开键不能相同，也不能与自由触控开关键冲突。");
                if self.profile.is_moba() || self.profile.mouse.pointer_click || !self.profile.mouse.look {
                    ui.small("此辅助仅在普通 FPS 视角方案中运行，当前方案不会自动识别。");
                }
                if ui.button("应用背包 / 地图设置").clicked() {
                    self.commit(self.profile.with_value(|value| value["panel_assist"] = self.form["panel_assist"].clone()));
                }
            }
        }
        ui.separator();egui::CollapsingHeader::new("高级配置").show(ui,|ui|{if ui.button("读取当前配置文本").clicked(){self.raw_json=serde_json::to_string_pretty(&self.profile.value).unwrap_or_default();}ui.add(egui::TextEdit::multiline(&mut self.raw_json).desired_rows(10).desired_width(f32::INFINITY));if ui.button("应用配置文本").clicked(){self.commit(serde_json::from_str(&self.raw_json).map_err(anyhow::Error::from).and_then(Profile::compile));}});
    }
    fn canvas(&mut self,ui:&mut egui::Ui){let available=ui.available_size();let fit=(available.x/self.size[0] as f32).min(available.y.max(240.)/self.size[1] as f32);let size=Vec2::new(self.size[0] as f32,self.size[1] as f32)*fit*self.zoom;let(response,painter)=ui.allocate_painter(size,Sense::click_and_drag());let rect=response.rect;painter.image(self.texture.id(),rect,Rect::from_min_max(Pos2::ZERO,Pos2::new(1.,1.)),Color32::WHITE);let to_screen=|p:[f64;2]|Pos2::new(rect.left()+p[0] as f32*rect.width(),rect.top()+p[1] as f32*rect.height());let normalized=|p:Pos2|[((p.x-rect.left())/rect.width()).clamp(0.,1.) as f64,((p.y-rect.top())/rect.height()).clamp(0.,1.) as f64];
        if !self.profile.is_moba(){
            let mouse=&self.profile.mouse;let bounds=Rect::from_min_max(to_screen([mouse.bounds[0],mouse.bounds[1]]),to_screen([mouse.bounds[2],mouse.bounds[3]]));painter.rect_stroke(bounds,0.,Stroke::new(1.5,YELLOW),egui::StrokeKind::Inside);for p in [bounds.left_top(),bounds.right_top(),bounds.right_bottom(),bounds.left_bottom()]{painter.rect_filled(Rect::from_center_size(p,Vec2::splat(7.)),1.,YELLOW);}let origin=to_screen(mouse.origin);painter.circle_stroke(origin,11.,Stroke::new(2.,YELLOW));painter.line_segment([origin-Vec2::new(16.,0.),origin+Vec2::new(16.,0.)],Stroke::new(1.,YELLOW));painter.line_segment([origin-Vec2::new(0.,16.),origin+Vec2::new(0.,16.)],Stroke::new(1.,YELLOW));
        }else if let Some(moba)=&self.profile.moba{
            let [jx,jy]=moba.joystick_center;let [rx,ry]=moba.joystick_radius;let center=to_screen([jx,jy]);
            let points=(0..=64).map(|i|{let a=i as f64*std::f64::consts::TAU/64.;to_screen([jx+rx*a.cos(),jy+ry*a.sin()])}).collect();
            painter.add(egui::Shape::line(points,Stroke::new(2.,GREEN)));
            painter.circle_filled(center,22.,GREEN);
            painter.text(center,egui::Align2::CENTER_CENTER,"右键移动",FontId::proportional(10.),Color32::WHITE);
            let hero=to_screen(moba.hero_center);
            painter.circle_stroke(hero,14.,Stroke::new(2.,CYAN));
            painter.line_segment([hero-Vec2::new(20.,0.),hero+Vec2::new(20.,0.)],Stroke::new(1.5,CYAN));
            painter.line_segment([hero-Vec2::new(0.,20.),hero+Vec2::new(0.,20.)],Stroke::new(1.5,CYAN));
            painter.text(hero+Vec2::new(0.,-22.),egui::Align2::CENTER_BOTTOM,"英雄",FontId::proportional(11.),CYAN);
            let cancel=to_screen(moba.cancel_point);
            painter.circle_stroke(cancel,18.,Stroke::new(2.,RED));
            painter.circle_filled(cancel,14.,Color32::from_rgba_unmultiplied(214,79,95,180));
            painter.text(cancel,egui::Align2::CENTER_CENTER,"取消",FontId::proportional(11.),Color32::WHITE);
        }
        if let Some([x,y,rx,ry])=editor_model::joystick_geometry(&self.profile){let center=to_screen([x,y]);let points=(0..=64).map(|i|{let a=i as f64*std::f64::consts::TAU/64.;to_screen([x+rx*a.cos(),y+ry*a.sin()])}).collect();painter.add(egui::Shape::line(points,Stroke::new(2.,GREEN)));painter.circle_filled(center,18.,GREEN);painter.text(center,egui::Align2::CENTER_CENTER,"WASD",FontId::proportional(12.),Color32::WHITE);}
        for (key,b) in &self.profile.bindings{let point=if b.kind=="joystick"{to_screen([b.to_x,b.to_y])}else{to_screen(b.position())};let color=if b.kind=="joystick"{GREEN}else if b.kind=="radial"{CYAN}else if b.kind=="hold"{if b.hold_mode==HoldMode::Radial{CYAN}else{RED}}else{BLUE};if b.kind=="joystick"{painter.line_segment([to_screen(b.position()),point],Stroke::new(1.,color));}let radius=if b.kind=="joystick"{12.}else{18.};painter.circle_filled(point,radius,color);if self.selected.as_ref()==Some(key){painter.circle_stroke(point,radius+3.,Stroke::new(2.,Color32::WHITE));}painter.text(point,egui::Align2::CENTER_CENTER,display_key(key),FontId::proportional(11.),Color32::WHITE);}
        if response.drag_started(){if let Some(pos)=response.interact_pointer_pos(){self.drag_before=Some(self.profile.clone());let point=normalized(pos);self.drag=if self.placement==2{Some(Drag::NewBounds(point))}else{self.hit(pos,rect)};if let Some(Drag::Binding(key)|Drag::Endpoint(key))=&self.drag{self.selected=Some(key.clone());self.tab=0;self.form_identity.clear();}else if matches!(&self.drag,Some(Drag::MobaHero|Drag::MobaJoystick|Drag::MobaCancel)){self.tab=3;self.form_identity.clear();}}}
        if response.dragged(){if let(Some(pos),Some(drag))=(response.interact_pointer_pos(),self.drag.clone()){let [x,y]=normalized(pos);let result=match drag{Drag::Binding(key)=>editor_model::move_binding(&self.profile,&key,x,y),Drag::Endpoint(key)=>self.profile.with_value(|v|{v["bindings"][&key]["to_x"]=x.into();v["bindings"][&key]["to_y"]=y.into();}),Drag::Origin=>editor_model::with_mouse_geometry(&self.profile,Some([x,y]),None),Drag::Bounds(index)=>{let mut b=self.profile.mouse.bounds;match index{0=>{b[0]=x;b[1]=y;},1=>{b[2]=x;b[1]=y;},2=>{b[2]=x;b[3]=y;},_=>{b[0]=x;b[3]=y;}}editor_model::with_mouse_geometry(&self.profile,None,Some(b))},Drag::NewBounds([sx,sy])=>editor_model::with_mouse_geometry(&self.profile,None,Some([sx.min(x),sy.min(y),sx.max(x),sy.max(y)])),Drag::MobaHero=>editor_model::move_moba_point(&self.profile,"hero_center",x,y),Drag::MobaJoystick=>editor_model::move_moba_point(&self.profile,"joystick_center",x,y),Drag::MobaCancel=>editor_model::move_moba_point(&self.profile,"cancel_point",x,y)};if let Ok(profile)=result{self.profile=profile;self.form_identity.clear();}}}
        if response.drag_stopped(){if let Some(before)=self.drag_before.take(){self.history.record(&before,&self.profile);}self.drag=None;self.placement=0;self.status="位置已更新，保存后生效".into();}
        if response.clicked(){if let Some(pos)=response.interact_pointer_pos(){let point=normalized(pos);if self.placement==3{if let Some(key)=self.selected.clone(){self.commit(self.profile.set_binding(&key,json!({"kind":"tap","x":point[0],"y":point[1]})));self.tab=0;}self.placement=0;}else if self.placement==1{self.commit(editor_model::with_mouse_geometry(&self.profile,Some(point),None));self.placement=0;}else if let Some(hit)=self.hit(pos,rect){match hit{Drag::Binding(key)|Drag::Endpoint(key)=>{self.selected=Some(key);self.tab=0;self.form_identity.clear();},Drag::Origin|Drag::Bounds(_)=>{self.tab=2;self.form_identity.clear();},Drag::MobaHero|Drag::MobaJoystick|Drag::MobaCancel=>{self.tab=3;self.form_identity.clear();},_=>{}}}}}
        if response.secondary_clicked(){if let Some(pos)=response.interact_pointer_pos(){if let Some(Drag::Binding(key)|Drag::Endpoint(key))=self.hit(pos,rect){self.commit(self.profile.remove_binding(&key));self.selected=None;}}}
    }
    fn hit(&self,pos:Pos2,rect:Rect)->Option<Drag>{let at=|x:f64,y:f64|Pos2::new(rect.left()+x as f32*rect.width(),rect.top()+y as f32*rect.height());for(key,b)in self.profile.bindings.iter().rev(){if b.kind=="joystick"{if pos.distance(at(b.to_x,b.to_y))<17.{return Some(Drag::Endpoint(key.clone()))}}else if pos.distance(at(b.x,b.y))<23.{return Some(Drag::Binding(key.clone()))}}if let Some([x,y,_,_])=editor_model::joystick_geometry(&self.profile){if pos.distance(at(x,y))<24.{return Some(Drag::Binding(editor_model::joystick_keys(&self.profile)[0].clone()))}}if self.profile.is_moba(){if let Some(moba)=&self.profile.moba{if pos.distance(at(moba.hero_center[0],moba.hero_center[1]))<22.{return Some(Drag::MobaHero)}if pos.distance(at(moba.joystick_center[0],moba.joystick_center[1]))<26.{return Some(Drag::MobaJoystick)}if pos.distance(at(moba.cancel_point[0],moba.cancel_point[1]))<22.{return Some(Drag::MobaCancel)}}return None}let m=&self.profile.mouse;if pos.distance(at(m.origin[0],m.origin[1]))<20.{return Some(Drag::Origin)}for (i,[x,y]) in [[m.bounds[0],m.bounds[1]],[m.bounds[2],m.bounds[1]],[m.bounds[2],m.bounds[3]],[m.bounds[0],m.bounds[3]]].into_iter().enumerate(){if pos.distance(at(x,y))<12.{return Some(Drag::Bounds(i))}}None}
    fn add_dialog(&mut self,ctx:&egui::Context){let Some(add)=&mut self.add else{return};let mut open=true;let mut submit=false;let captured=if add.capturing{let mut captured=ctx.input_mut(|input|{let mut captured=None;input.events.retain(|event|{let name=match event{egui::Event::MouseWheel{delta,..}=>Some(if delta.x.abs()>delta.y.abs(){if delta.x>0.{"MOUSE_WHEEL_RIGHT"}else{"MOUSE_WHEEL_LEFT"}}else if delta.y>0.{"MOUSE_WHEEL_UP"}else{"MOUSE_WHEEL_DOWN"}.into()),_=>None};if let Some(name)=name{add.name=name;add.capturing=false;captured=Some(());return false}false});captured});if add.capturing{if let Some(name)=crate::win_input::capture_key(&mut add.pressed){add.name=name;add.capturing=false;captured=Some(());}}ctx.request_repaint_after(std::time::Duration::from_millis(16));captured}else{None};
        let replacing=add.replace.is_some();
        let finger_toggle=add.finger_toggle;
        egui::Window::new(if finger_toggle{"设置自由触控开关键"}else if replacing{"重新捕获按键"}else{"添加按键"}).id(egui::Id::unique(("add",self.session.sequence))).open(&mut open).collapsible(false).resizable(false).show(ctx,|ui|{ui.label(if finger_toggle{"按下要用作自由触控开关的键盘键或鼠标按键。"}else{"先捕获任意键盘、鼠标或滚轮按键，再选择该按键的功能。"});if replacing{ui.small("重绑只替换按键，保留原操作类型、坐标和摇杆参数。");}ui.label(if captured.is_some(){format!("已捕获：{}",add.name)}else{format!("当前：{}",if add.name.is_empty(){"未捕获"}else{&add.name})});if ui.button(if add.capturing{"正在捕获… 请按任意键"}else{"捕获按键"}).clicked(){add.name.clear();crate::win_input::prime_capture(&mut add.pressed);add.capturing=true;}if !finger_toggle{let kinds=[("tap","点击"),("hold","长按"),("hold_radial","打药轮盘"),("joystick","摇杆")];if replacing{ui.add_enabled_ui(false,|ui|choice(ui,"功能",&mut add.kind,&kinds));}else{choice(ui,"功能",&mut add.kind,&kinds);}if add.kind=="hold_radial"{ui.small(HoldMode::Radial.hint());}if add.kind=="joystick"&&!replacing{choice(ui,"方向",&mut add.direction,&[("","请选择方向"),("up","上"),("left","左"),("down","下"),("right","右")]);}}if ui.add_enabled(!add.name.is_empty()&&!add.capturing,egui::Button::new(if finger_toggle{"设置开关键"}else if replacing{"应用重绑"}else{"添加"})).clicked(){submit=true;}});
        if submit{let add=self.add.as_ref().unwrap();let result=if add.finger_toggle{editor_model::set_finger_toggle_key(&self.profile,Some(add.name.as_str()))}else if let Some(old)=&add.replace{editor_model::rebind_key(&self.profile,old,&add.name)}else{editor_model::new_binding(&self.profile,&add.name,&add.kind,(!add.direction.is_empty()).then_some(add.direction.as_str()))};if result.is_ok(){if add.finger_toggle{self.selected=None;self.tab=4;}else{self.selected=normalize_key(&add.name).ok();self.tab=0;}}self.commit(result);if self.status.starts_with("已修改"){self.add=None;}}else if !open{self.add=None;}
    }
}
fn display_key(key:&str)->String{match key{"MOUSE_LEFT"=>"左键".into(),"MOUSE_RIGHT"=>"右键".into(),"MOUSE_MIDDLE"=>"中键".into(),"MOUSE_4"=>"侧4".into(),"MOUSE_5"=>"侧5".into(),"MOUSE_WHEEL_UP"=>"滚↑".into(),"MOUSE_WHEEL_DOWN"=>"滚↓".into(),_=>key.to_owned()}}
pub fn egui_key(key:egui::Key)->String{let text=format!("{key:?}");match text.as_str(){"ArrowUp"=>"UP".into(),"ArrowDown"=>"DOWN".into(),"ArrowLeft"=>"LEFT".into(),"ArrowRight"=>"RIGHT".into(),"Escape"=>"ESC".into(),_=>text.strip_prefix("Num").unwrap_or(&text).to_uppercase()}}
