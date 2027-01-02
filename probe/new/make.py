"""Pages of invented names for the probe, rendered with the fonts of the computer it runs on.
known: the six places of the report. other: names and looks that nothing was tuned on. Each screen shows 4 s."""
import json, pathlib, re, subprocess, sys, html
KNOWN=["DJ P.","JM R.","LJ S.","PJ G.","CJ B."]; OTHER=["EJ N.","BJ L.","RV T.","JP Q.","AC D."]
A='<i class="pic" style="left:-44px;top:-8px"></i>'; SQ='<i class="pic" style="left:-42px;top:-8px;border-radius:4px"></i>'
# name, background, html around the name
K=[("blue","#fff",A+'<b class=n style="color:#1877f2;font-weight:700">{n}</b><u style="color:#65676b"> · 3h</u>'),
("dark square","#18191a",'<span class=box style="background:#242526;padding:14px 60px 14px 58px;left:-58px;top:-14px;position:relative">'+SQ.replace("-42px","14px").replace("top:-8px","top:8px")+'<b class=n style="color:#e4e6eb;font-weight:600">{n}</b></span>'),
("bubble","#fff",'<span class=box style="background:#f0f2f5;border-radius:18px;padding:8px 14px"><b class=n style="color:#050505;font-weight:600">{n}</b><br><u style="color:#050505">Nice one, thank you!</u></span>'),
("badge","#fff",'<b class=n style="color:#1d2129;font-weight:600">{n}</b> <span class=box style="background:#e7f3ff;color:#1877f2;border-radius:4px;padding:2px 6px;font-size:12px">Admin</span>'),
("label","#eef0f3",'<span class=box style="background:#1877f2;border-radius:6px;padding:4px 8px"><b class=n style="color:#fff;font-weight:600">{n}</b></span>'),
("sentence","#fff",'<u style="color:#1d2129">Thanks to <b class=n style="font-weight:400">{n}</b> for the tools</u>')]
O=[("violet pill","#15171c",'<span class=box style="background:#7c3aed;border-radius:99px;padding:3px 12px"><b class=n style="color:#fff;font-weight:700">{n}</b></span>'),
("outline","#fff",'<span class=box style="border:1px solid #888;border-radius:99px;padding:4px 10px"><b class=n style="color:#333;font-weight:500">{n}</b></span>'),
("dark bubble","#0b141a",'<span class=box style="background:#005c4b;border-radius:10px;padding:6px 10px"><b class=n style="color:#e9edef;font-weight:600">{n}</b><br><u style="color:#e9edef">On my way now</u></span>'),
("link date","#fff",A.replace("-44px","-40px")+'<b class=n style="color:#0a66c2;font-weight:600;text-decoration:underline">{n}</b><u style="color:#666"> 2d</u>'),
("serif","#faf7f0",'<b class=n style="color:#222;font-family:Georgia,serif;font-weight:700">{n}</b><u style="font-family:Georgia,serif"> replied to you</u>'),
("star badge","#1b1d22",'<b class=n style="color:#f2f3f5;font-family:Arial;font-weight:700">{n}</b> <span class=box style="background:#5865f2;color:#fff;border-radius:3px;padding:1px 5px;font-size:11px;font-family:Arial">MOD</span>')]
L=["Ana M. Lopez","Maria Go","J. Cruz","Rosa Sta. Maria","MA. Teresa Cruz"]
LONG=[("long light","#fff",A+'<b class=n style="color:#1d2129;font-weight:600">{n}</b>'),("long dark","#18191a",A+'<b class=n style="color:#e4e6eb;font-weight:600">{n}</b>')]
def page(name,sets):
    out=[]
    for s,(look,bg,body,names) in enumerate(sets):
        out.append(f'<section style="top:{s*1080}px;background:{bg}"></section>')
        for i in range(40):
            n=names[i%5]; x=110+(i%5)*360; y=s*1080+60+(i//5)*125
            out.append(f'<div data-l="{look}" data-t="{n}" style="left:{x}px;top:{y}px;font-size:{13+i//5}px">{body.replace("{n}",n)}</div>')
    css="""*{margin:0;padding:0}html,body{width:1920px;overflow:hidden;font-family:'Segoe UI',Arial,sans-serif}section{position:absolute;left:0;width:1920px;height:1080px}div{position:absolute;white-space:nowrap}u{text-decoration:none}.box{display:inline-block;position:relative}.pic{position:absolute;width:36px;height:36px;border-radius:50%;background:linear-gradient(135deg,#7aa2c9,#c98f7a)}"""
    js="""addEventListener('load',()=>{const o=[...document.querySelectorAll('.n')].map(e=>{const r=e.getBoundingClientRect(),d=e.closest('div');return{t:d.dataset.t,l:d.dataset.l,x:r.x,y:r.y,w:r.width,h:r.height,size:parseFloat(getComputedStyle(d).fontSize)}});const p=document.createElement('pre');p.id='where';p.style.display='none';p.textContent=JSON.stringify(o);document.body.append(p)})"""
    n=len(sets); f=pathlib.Path(f"{name}.html").resolve()
    f.write_text(f"<!doctype html><meta charset=utf-8><style>{css}body{{height:{n*1080}px}}</style><script>{js}</script><body>"+"".join(out),"utf-8")
    base=[sys.argv[1],"--headless=new","--disable-gpu","--no-sandbox","--hide-scrollbars","--force-device-scale-factor=1",f"--window-size=1920,{n*1080}",f"--user-data-dir={pathlib.Path('prof').resolve()}"]
    subprocess.run(base+[f"--screenshot={pathlib.Path(name+'.png').resolve()}",f.as_uri()],check=True,timeout=120)
    dom=subprocess.run(base+["--dump-dom",f.as_uri()],check=True,timeout=120,capture_output=True).stdout.decode("utf-8","replace")
    where=json.loads(html.unescape(re.search(r'<pre id="where"[^>]*>(.*?)</pre>',dom,re.S).group(1))); json.dump(where,open(name+".where.json","w")); print(name,len(where),"names")
    subprocess.run(["ffmpeg","-y","-v","error","-loop","1","-framerate","30","-i",name+".png","-t",str(n*4),"-vf",f"crop=1920:1080:0:'1080*floor(n/120)',format=yuv420p","-c:v","libx264","-preset","fast","-crf","16",name+".mp4"],check=True)
page("known",[(a,b,c,KNOWN) for a,b,c in K]); page("other",[(a,b,c,OTHER) for a,b,c in O]); page("long",[(a,b,c,L) for a,b,c in LONG])
