#!/usr/bin/env python3
"""Disposable native portrait edit, independent mix, titles and review. No cloud calls."""
import cmath
import math
import struct
import hashlib
import json
import os
from pathlib import Path
import runpy
import subprocess as sp

root = Path(__file__).resolve().parents[1]
h = runpy.run_path(str(root / 'scripts/verify-rough-cut.py'))

def ff(*args):
    return sp.check_output([os.environ.get('FFMPEG', 'ffmpeg'), '-nostdin', '-v', 'error', *map(str,args)])

def relative_gain(movie, second):
    samples = ff('-i',movie,'-vn','-ac','1','-ar','8000','-f','s16le','-')
    i=(8000*second+1200)*2
    values=struct.unpack('<4800h',samples[i:i+9600])
    def strength(f):
        return abs(sum(x*cmath.exp(-2j*math.pi*f*k/8000) for k,x in enumerate(values)))
    return round(20*math.log10(strength(770)/strength(440)),1)

def verify(work, origin, *args):
    req = lambda *a,**kw: h['request'](origin,*a,**kw)
    a,b,c = (work/name for name in ['a.mp4','b.mp4','music.wav'])
    ff('-f','lavfi','-i',"color=red:s=1080x1920:r=30:d=3,drawbox=x=350:y=800:w=230:h=200:color=lime:t=fill:enable='between(n,21,22)'",
       '-f','lavfi','-i','sine=frequency=440:sample_rate=48000:duration=3','-c:v','libx264','-preset','ultrafast','-c:a','aac',a)
    ff('-f','lavfi','-i','color=yellow:s=640x360:r=30:d=3,drawbox=x=430:y=0:w=210:h=360:color=blue:t=fill',b)
    ff('-f','lavfi','-i','sine=frequency=770:sample_rate=48000:duration=3',c)
    task=h['begin'](origin,[a,b,c],'', brief='竖屏，保留旁白，换产品特写，打片名，音乐压低',target='9:16')
    src=task['sources'][0]
    assert (src['width'],src['height'])==(1080,1920)
    assert src['motion_frames'] and any(21<=f<=22 for f in src['sample_frames']),src
    url='/api/rough-cuts/'+task['run_id']
    rev=task['expected_revision']
    snd=lambda s,i,j,g:dict(source=s,in_frame=i,out_frame=j,start_frame=i,gain_db=g)
    proposal=dict(expected_revision=rev,output=dict(width=1080,height=1920,framing='fit',reason='手机全屏，特写保留右侧主体'),
                  clips=[dict(source=1,in_frame=0,out_frame=30),dict(source=2,in_frame=0,out_frame=30,layout=dict(framing='fill',x=100,y=50))],
                  voice=[snd(1,0,60,0)],music=[snd(3,0,30,-24),snd(3,30,60,0)],
                  titles=[dict(text='产品特写',position='top',start_frame=3,end_frame=23),
                          dict(text='实机演示',position='bottom',start_frame=23,end_frame=60)])
    for bad in [dict(output=h['OUTPUT']),dict(music=[snd(3,0,61,0)]),dict(voice=[snd(2,0,30,0)]),
                dict(titles=proposal['titles']*2),dict(clips=[dict(source=3,in_frame=0,out_frame=30)])]:
        req(url+'/proposal',{**proposal,**bad},status=422)
    proposal['delivery']=dict(duration_ms=2000,end_title=dict(text='实机演示',min_ms=1000),
                              keep_voice=[dict(source=1,in_frame=0,out_frame=44,quote='测试音')])
    plan=req(url+'/proposal',proposal)
    assert req(url)==plan
    req(url+'/proposal',{**proposal,'output':h['OUTPUT']},status=409)
    confirm=dict(expected_revision=rev,confirmed=True,delivery_key=plan['delivery_check']['key'],auditioned=True)
    p=req(url+'/apply',confirm)
    movie=Path(next(i['path'] for i in p['artifacts'] if i['role']=='preview_video'))
    seq=req('/api/projects/'+p['id']+'/inspect/filmcraft')['sequence']
    assert len(seq['video'][1]['items'])==2 and len(seq['audio'][0]['items'])==1
    assert [s['gainDb'] for s in seq['audio'][1]['items']]==[-24,0]
    # Check every frame along its midline for black bars and the exact switch.
    rgb=ff('-i',movie,'-vf','crop=iw:2:0:ih/2,format=rgb24','-an','-f','rawvideo','-')
    assert len(rgb)==60*1080*6
    for n in range(60):
        row=rgb[n*6480:n*6480+3240]
        assert all(max(row[k:k+3])>80 for k in range(0,3240,3))
        assert row[0 if n<30 else 2]>160
    # Titles must appear in the actual export, not just the native track.
    strip=ff('-i',movie,'-vf',"select=eq(n\\,9),crop=iw:380:0:0,format=rgb24",'-an','-frames:v','1','-f','rawvideo','-')
    assert sum(min(strip[j:j+3])>200 for j in range(0,len(strip),3))>100
    print('portrait, motion peak, voice, stepped gain, native titles and export passed',flush=True)

    digest=lambda f:hashlib.sha256(f.read_bytes()).digest()
    files=[movie,Path(p['native']['filmcraft']['path'])]
    before=[digest(f) for f in files]
    check='/api/projects/'+p['id']+'/cut-review'
    task=req(check,dict(expected_revision=p['revision']))
    assert task==req(check)
    risks=task['review']['local']
    assert any(f['frame']==30 and 'RMS' in f['problem'] for f in risks),risks
    assert any(f['frame']==30 and '裁切' in f['problem'] for f in risks),risks
    endpoint='/api/rough-cuts/'+task['run_id']
    assert req(endpoint+'/frames/0/30',decode=False).startswith(bytes.fromhex('ffd8'))
    edit=task['review']['original']
    edit['music'][1]['gain_db']=-26
    action=dict(edit=edit,report=dict(summary='后半段的配乐需要压低',findings=[risks[-1]]),
                expected_revision=task['expected_revision'])
    req(endpoint+'/proposal',proposal,status=400)
    req(endpoint+'/review',{**action,'report':dict(summary='错误',findings=[dict(risks[0],frame=60)])},status=400)
    env={**os.environ,'CUTBOT_ROOT':str(root),'CUTBOT_DATA_DIR':str(work/'data'),
         'CUTBOT_PROVIDERS_CONFIG':str(work/'providers.toml')}
    patch=[dict(path='/music/1/gain_db',value=-26)]
    for bad in [patch*2, [dict(path='/music/2/gain_db',value=0)],
                [dict(path='/expected_revision',value=0)], [dict(path='/music/1/gain_db',value='-26')]]:
        req(endpoint+'/review',{**action,'edit':bad},status=400)
    req(endpoint+'/review',{**action,'edit':[dict(path='/music/1/gain_db',value=7)]},status=422)
    call=dict(jsonrpc='2.0',id=1,method='tools/call',params=dict(name='submit_cut_review',
              arguments=dict(action,run_id=task['run_id'],edit=patch)))
    reply=json.loads(sp.check_output([h['BINARY'],'mcp'],env=env,text=True,input=json.dumps(call)+'\n'))['result']
    assert not reply['isError'],reply
    pending=req(endpoint+'/review',action)
    assert pending==req(check) and all(pending[k]==v for k,v in edit.items())
    assert reply['structuredContent']['status']==pending['status'] and 'sources' not in reply['structuredContent']
    confirm['delivery_key']=pending['delivery_check']['key']
    confirm['expected_revision']=task['expected_revision']
    req(endpoint+'/apply',dict(confirm,confirmed=False),status=409)
    data=movie.read_bytes()
    movie.write_bytes(data+b'changed')
    req(endpoint+'/apply',confirm,status=409)
    movie.write_bytes(data)
    if args[-1]:
        sp.run(['node','scripts/verify-editorial-ui.cjs',str(work)],check=True,timeout=120)
    q=req(endpoint+'/apply',confirm)
    assert q['id']!=p['id'] and [digest(f) for f in files]==before
    def mcp(name, **args):
        obj=dict(jsonrpc='2.0',id=1,method='tools/call',params=dict(name=name,arguments=dict(run_id=task['run_id'],**args)))
        return json.loads(sp.check_output([h['BINARY'],'mcp'],env=env,text=True,input=json.dumps(obj)+'\n'))['result']
    checked=mcp('get_rough_cut')['structuredContent']['export_checks']
    assert checked['decoded_frames']==60 and checked['unchanged']==['video'] and checked['warnings']==1,checked
    import base64
    frames=[0,2,3,11,30]
    content=mcp('rough_cut_frame',source=0,frames=frames)['content']
    seen={}
    for label,img in zip(content[::2],content[1::2]):
        for f in json.loads(label['text'].split(':')[1]):
            seen[f]=base64.b64decode(img['data'])
    assert sorted(seen)==frames
    for f,jpg in seen.items():
        assert req(endpoint+'/frames/0/'+str(f),decode=False)==jpg
    assert mcp('rough_cut_frame',source=0,frames=[3,2])['isError']
    assert mcp('rough_cut_frame',source=0,frames=[3,4],detail=dict(edge=960,rect=[0,0,800,400]))['content'][1]['type']=='image'
    assert mcp('get_rough_cut')['structuredContent']['delivery_verified']
    after=Path(next(i['path'] for i in q['artifacts'] if i['role']=='preview_video'))
    deltas=[relative_gain(v,i) for v in [movie,after] for i in [0,1]]
    assert all(abs(a-b)<1 for a,b in zip(deltas,[-24,0,-24,-26])),deltas
    print("Measured music vs main track in dB",deltas)
    second=req('/api/projects/'+q['id']+'/cut-review',dict(expected_revision=q['revision']))
    assert all('RMS' not in f['problem'] for f in second['review']['local'])
    new='/api/rough-cuts/'+second['run_id']
    report=dict(summary='无需进一步改动',findings=[])
    run=req(new+'/review',dict(expected_revision=second['expected_revision'],report=report,edit=None))
    assert run['status']=='reviewed' and req(new)==run
    req(new+'/apply',confirm,status=400)
    print('MCP review, mix risk, revision, no changes and original hashes passed')
    verify_local(origin, a)


def verify_local(origin, source):
    def req(*args, **kwargs):
        return h['request'](origin, *args, **kwargs)

    run = h['begin'](origin, [source], '', brief='两段连续画面和一个标题')
    base = f'/api/rough-cuts/{run["run_id"]}'
    rev = run['expected_revision']
    req(base+'/proposal', dict(expected_revision=rev, output=h['OUTPUT'], clips=[
        dict(source=1,in_frame=0,out_frame=20), dict(source=1,in_frame=40,out_frame=75),
    ], titles=[dict(text='演示',position='top',start_frame=2,end_frame=14)]))
    project = req(base+'/apply', dict(expected_revision=rev,confirmed=True))
    studio = f'/api/projects/{project["id"]}'
    movie = Path(project['native']['filmcraft']['path']).with_name('final.mp4')
    before = movie.read_bytes()
    started = req(studio+'/local-cut', dict(expected_revision=project['revision']))
    assert req(studio+'/local-cut') == started
    edit = f'/api/rough-cuts/{started["run_id"]}'
    expected = dict(expected_revision=started['expected_revision'])
    trimmed = req(edit+'/local-edit', dict(**expected, change=dict(kind='clip',index=0,in_frame=5,out_frame=18)))
    key = trimmed['planner']['key']
    assert trimmed['duration_frames'] == 48
    assert req(edit+'/review-media/current', decode=False) == before == movie.read_bytes()
    assert req(edit+'/review-media/'+key, decode=False) != before
    # A second preview incorporates the first change but invalidates its authorization.
    title = req(edit+'/local-edit', dict(**expected, key=key, change=dict(kind='title',index=0,text='开场')))
    confirmation = dict(**expected, confirmed=True, confirm_native_closed=True)
    req(edit+'/apply', dict(confirmation, manual_key=key), status=400)
    key = title['planner']['key']
    preview = req(edit+'/review-media/'+key, decode=False)
    req(edit+'/apply', dict(confirmation, manual_key=key, confirm_native_closed=False), status=400)
    applied = req(edit+'/apply', dict(confirmation, manual_key=key))
    assert applied == req(edit+'/apply', dict(confirmation, manual_key=key))
    assert applied['id'] == project['id'] and applied['revision'] == project['revision'] + 1
    assert preview == movie.read_bytes() == req(edit+'/review-media/'+key, decode=False)
    seq = req(studio+'/inspect/filmcraft')['sequence']
    assert [c['startFrame'] for c in seq['video'][0]['items']] == [0,13]
    assert [c['startFrame'] for c in seq['audio'][0]['items']] == [0,13]
    assert seq['durationFrames'] == 48
    audit = req(studio+'/cut-review', dict(expected_revision=applied['revision']))
    evidence = f'/api/rough-cuts/{audit["run_id"]}/review-media'
    assert req(evidence+'/before', decode=False) == before
    assert req(evidence+'/current', decode=False) == preview
    rolled = req(studio+'/rollback', dict(expected_revision=applied['revision'],
                 to_revision=project['revision'], confirm_native_closed=True))
    assert rolled['revision'] == applied['revision'] + 1 and movie.read_bytes() == before
    assert req(evidence+'/current', decode=False) == preview
    req(edit+'/local-edit', dict(**expected, key=key, change=dict(kind='reset')), status=409)
    assert req(studio+'/local-cut') is None
    assert req(studio+'/cut-review', dict(expected_revision=rolled['revision']))['review']['frames'] == 55
    draft = req(studio+'/local-cut', dict(expected_revision=rolled['revision']))
    draft_url = f'/api/rough-cuts/{draft["run_id"]}'
    candidate = req(draft_url+'/local-edit', dict(expected_revision=rolled['revision'],
                    change=dict(kind='title',index=0,text='另一个版本')))
    req(studio+'/rollback', dict(expected_revision=rolled['revision'], to_revision=applied['revision'],
                                confirm_native_closed=True))
    denied = req(draft_url+'/apply', dict(expected_revision=rolled['revision'], confirmed=True,
                 confirm_native_closed=True, manual_key=candidate['planner']['key']), status=409)
    assert denied['code'] == 'revision_conflict' and movie.read_bytes() == preview
    print('Revision-bound playable local trim and title previews, comparison and undo passed')

if __name__=='__main__':
    server = runpy.run_path(str(root / 'scripts/verify-dialogue.py'))['main']
    server.__globals__['verify'] = verify
    server()
