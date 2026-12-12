"""Generate immutable Rust compatibility fixtures from the saved Python baseline."""
from pathlib import Path
import copy
import json
import random
import sys

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / '.build' / 'rust-migration-baseline'))
from mapping import MappingEngine, compile_profile, profile_to_dict
from coordinate_mapper import CoordinateMapper

base = json.loads((ROOT / 'profiles/default.json').read_text(encoding='utf-8'))
scenarios = []
for index in range(30):
    rng = random.Random(8701 + index)
    profile = copy.deepcopy(base)
    for binding in profile['bindings'].values():
        binding['jitter'] = 0
    profile['bindings']['MOUSE_WHEEL_UP'] = {'kind': 'tap', 'x': .7, 'y': .7}
    profile['bindings']['MOUSE_WHEEL_DOWN'] = {'kind': 'tap', 'x': .6, 'y': .7, 'tap_ms': 48}
    profile['joystick_options']['opposite'] = ('last', 'cancel')[index % 2]
    profile['joystick_options']['radius_modifier'] = {'key': 'F7', 'scale': 1.8}
    profile['joystick_options']['auto_sprint']['forward_full'] = bool(index % 2)
    profile['touch_motion'] = (
        {'tap_ms': 0, 'joystick_ms': 0, 'look_lift_ms': 0, 'look_idle_ms': 0},
        {'tap_ms': 32, 'joystick_ms': 45, 'look_lift_ms': 12, 'look_idle_ms': 140},
        {'tap_ms': 48, 'joystick_ms': 80, 'look_lift_ms': 20, 'look_idle_ms': 180},
    )[index % 3]
    profile['mouse'].update(invert_x=bool(index % 2), invert_y=bool(index % 3), sensitivity_x=.00031, sensitivity_y=.00027, edge_margin=.001)
    now = [0.]
    events = []
    engine = MappingEngine(profile, lambda *event: events.append(list(event)), clock=lambda: now[0])
    operations = []
    def operation(op, **fields):
        now[0] += fields.pop('dt', .01)
        item = {'op': op, 'now': now[0], **fields}
        operations.append(item)
        if op == 'key': engine.key(item['name'], item['down'])
        elif op == 'mouse': engine.mouse(item['dx'], item['dy'])
        elif op == 'tick': engine.tick(now[0])
        elif op == 'tap': engine.tap(item['x'], item['y'], token=item['token'], duration_ms=item.get('duration_ms'))
        elif op == 'touch': engine.touch(item['action'], item['id'], item['x'], item['y'])
        elif op == 'release': engine.release_all()
        elif op == 'reset_look': engine.reset_look()
    operation('key', name='W', down=True)
    operation('tick', dt=.5)
    operation('key', name='D', down=True)
    operation('tick', dt=.2)
    operation('key', name='F6', down=True)
    operation('tick', dt=.2)
    operation('release')
    for _ in range(180):
        choice = rng.randrange(10)
        dt = rng.choice([0., .001, .008, .016, .05, .2, .6])
        if choice < 4:
            operation('key', name=rng.choice(['W','A','S','D','R','C','LSHIFT','RSHIFT','F6','F7','MOUSE_LEFT','MOUSE_RIGHT','MOUSE_WHEEL_UP','UNKNOWN']), down=bool(rng.randrange(2)), dt=dt)
        elif choice < 6:
            operation('mouse', dx=rng.randint(-40000,40000), dy=rng.randint(-40000,40000), dt=dt)
        elif choice < 8:
            operation('tick', dt=dt)
        elif choice == 8:
            operation('tap', x=rng.random(), y=rng.random(), token='pointer', dt=dt)
        else:
            operation('release', dt=dt)
    operation('touch', action='down', id=99, x=.2, y=.3)
    operation('touch', action='move', id=99, x=.6, y=.8)
    operation('touch', action='up', id=99, x=.6, y=.8)
    operation('release')
    operation('tick', dt=10.)
    scenarios.append({'name': f'mapping-{index}', 'profile': profile, 'normalized': profile_to_dict(compile_profile(profile)), 'operations': operations, 'events': events})

validation = []
def validate_case(name, value):
    try:
        normalized = profile_to_dict(compile_profile(value))
    except (ValueError, TypeError, KeyError):
        validation.append({'name': name, 'profile': value, 'valid': False})
    else:
        validation.append({'name': name, 'profile': value, 'valid': True, 'normalized': normalized})
validate_case('original', base)
for field, values in {
    'version': [-1,2,True,1.,'1',None], 'schema': ['other',None,1],
    'name': [None,1,[],{}], 'screen':[None,[],1],
    'bindings':[None,[],{},True], 'hotkeys':[None,[],{'unknown':'F6'},{'finger_toggle':'ALT'},{'finger_toggle':'MOUSE_LEFT'}],
    'touch_motion':[None,[],{'tap_ms':-1},{'joystick_ms':201},{'look_lift_ms':81},{'look_idle_ms':2001},{'unknown':1},{'tap_ms':True}],
    'mouse':[None,[],{'origin':[0,0]},{'bounds':[.2,.2,.1,.1]},{'sensitivity':0},{'invert_x':1},{'look':None}],
    'joystick_options':[None,[],{'opposite':'invalid'},{'walk_modifier':{'key':'W'}},{'auto_sprint':{'key':'S'}}],
}.items():
    for index, value in enumerate(values):
        candidate = copy.deepcopy(base); candidate[field] = value
        validate_case(f'{field}-{index}', candidate)
for field, values in {'x':[None,True,-.1,1.1,'0.5'], 'kind':[None,1,'unknown'], 'jitter':[-1,.21,False], 'jitter_hz':[0,61,None], 'tap_ms':[-1,251,None]}.items():
    for index, value in enumerate(values):
        candidate=copy.deepcopy(base); candidate['bindings']['R'][field]=value
        validate_case(f'binding-{field}-{index}',candidate)
candidate=copy.deepcopy(base); candidate.pop('schema');candidate.pop('version');candidate['metadata']={'中文':'保留'};candidate['bindings']['r']=candidate['bindings'].pop('R');candidate['bindings']['r']['to_x']={'extension':'keep'}
validate_case('legacy-alias-extensions',candidate)
candidate=copy.deepcopy(base);candidate['joystick']={'center':[.2,.7],'radius':[.1,.2],'keys':{'up':'UP','left':'LEFT','down':'DOWN','right':'RIGHT'},'opposite':'cancel'};candidate['bindings']={'R':{'x':.8,'y':.8}};candidate.pop('joystick_options')
validate_case('group-joystick',candidate)

coordinates=[]
for size in ([1,1],[3,5],[1080,2400],[1826,849]):
    for rotation in (0,90,180,270):
        mapper=CoordinateMapper(tuple(size),(640,360),rotation)
        for x,y in [(0,0),(.5,.5),(1,1),(.25,.75),(-.1,1.2)]:
            coordinates.append({'mapper':{'device_size':size,'video_size':[640,360],'rotation':rotation},'point':[x,y],'device':mapper.video_to_device(x,y),'pixels':mapper.device_pixels(x,y)})
fixture={'scenarios':scenarios,'validation':validation,'coordinates':coordinates}
target=ROOT/'tests/fixtures/python_compatibility.json';target.parent.mkdir(parents=True,exist_ok=True);target.write_text(json.dumps(fixture,ensure_ascii=False,separators=(',',':')),encoding='utf-8')
print(f'{len(scenarios)} mapping traces / {sum(len(s["operations"]) for s in scenarios)} operations / {sum(len(s["events"]) for s in scenarios)} events / {len(validation)} profile cases / {len(coordinates)} coordinate cases')
