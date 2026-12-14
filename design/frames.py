"""Run with python3 frames.py to rebuild the static, editable 1440 × 900 Doop frames."""
from pathlib import Path
from html import escape
import re

OUT = Path(__file__).resolve().parent
icons = {
    "panel": "M3 4h18v16H3z M9 4v16",
    "right": "M3 4h18v16H3z M15 4v16",
    "down": "m6 9 6 6 6-6",
    "next": "m9 6 6 6-6 6",
    "plus": "M5 12h14M12 5v14",
    "search": "M17 10a7 7 0 1 1-14 0 7 7 0 1 1 14 0Zm-2 5 6 6",
    "settings": "m9 3 1-1h4l.9 3 2.1 1.2 3-.6 2 3.4-2.1 2.3v2L22 15l-2 3.5-3-.6-2.1 1.2L14 22h-4l-1-2.9-2-1.2-3 .6L2 15l2-1.9v-2L2 9l2-3.4 3 .6L9 5Z M15.5 12a3.5 3.5 0 1 1-7 0 3.5 3.5 0 1 1 7 0Z",
    "folder": "M2.5 6a2 2 0 0 1 2-2H10l2 3h7.5a2 2 0 0 1 2 2v9a2 2 0 0 1-2 2h-15a2 2 0 0 1-2-2Z",
    "folder-open": "M2 17V6a2 2 0 0 1 2-2h5l3 3h6a2 2 0 0 1 2 2M2 19l3-8h17l-3 9H3Z",
    "collection": "m3 7 9-5 9 5-9 5Z M3 12l9 5 9-5 M3 17l9 5 9-5",
    "x": "m6 6 12 12M18 6 6 18",
    "dots": "M4 12h.1M12 12h.1M20 12h.1",
    "save": "M4 3h12l5 5v13H3V3ZM8 3v6h8V3M7 21v-8h10v8",
    "code": "m7 6-6 6 6 6M17 6l6 6-6 6M14 3l-4 18",
    "copy": "M9 9h12v12H9ZM5 15H3V3h12v2",
    "enter": "M20 5v9H4m6-6-6 6 6 6",
    "check": "m4 12 5 5 11-11",
    "arrow": "M4 12h16m-7-7 7 7-7 7",
    "wrap": "M3 5h18M3 11h14a4 4 0 0 1 0 8h-5m3-3-3 3 3 3M3 17h4",
    "expand": "M4 9V4h5m6 0h5v5M4 15v5h5m6 0h5v-5",
    "key": "M21 8a6 6 0 1 1-12 0 6 6 0 1 1 12 0Zm-10 5L3 21H1v-5l8-8m7-2h.1",
    "import": "M3 14v6h18v-6M12 3v12m-5-5 5 5 5-5",
    "sliders": "M3 6h3m4 0h11M3 12h11m4 0h3M3 18h5m4 0h9M6 4h4v4H6zM14 10h4v4h-4zM8 16h4v4H8z",
    "warn": "m12 3 10 17H2ZM12 9v4m0 3v.2",
    "lock": "M5 10h14v11H5ZM8 10V7a4 4 0 1 1 8 0v3M12 15v2",
    "clock": "M22 12a10 10 0 1 1-20 0 10 10 0 1 1 20 0ZM12 6v6l4 2",
    "local": "M3 4h18v13H3zM12 17v3m-5 0h10",
    "circle": "M22 12a10 10 0 1 1-20 0 10 10 0 1 1 20 0ZM7 12l3 3 7-7",
    "eye": "M2 12Q12-3 22 12 12 27 2 12ZM15 12a3 3 0 1 1-6 0 3 3 0 0 1 6 0Z",
    "history": "M3 4v6h6M3 10a9 9 0 1 1 1 7M12 7v5l4 2",
    "terminal": "M3 4h18v16H3ZM7 9l3 3-3 3m6 0h4",
}
def i(name, px=15):
    weight = 4 if name=='dots' else 2.2 if name=='check' else 1.65
    return f'<svg width="{px}" height="{px}" viewBox="0 0 24 24" fill="none" stroke="currentColor" stroke-width="{weight}" stroke-linecap="round" stroke-linejoin="round"><path d="{icons[name]}"/></svg>'

css = """
*{box-sizing:border-box}
body{margin:0;background:#0a0a0a}
.api{--edge:#323232;--mut:#a1a1a1;--dim:#858585;--ink:#f2f2f2;--mono:"IBM Plex Mono","JetBrains Mono","Adwaita Mono",Consolas,monospace;
width:1440px;height:900px;position:relative;overflow:hidden;color:var(--ink);background:#090909;font:450 13px/1.4 Inter,"Adwaita Sans","Segoe UI",Arial,sans-serif;letter-spacing:-.06px;font-variant-numeric:tabular-nums}
.api svg{flex-shrink:0;display:block}
.row,.btn,.chip,.box,.action,.opt,.nav,.title,.active,.method,.item,.cell,.fl,.status,.split,.switch,.cmd,.chiplet,.warn,.cue,.client,.clabel{display:flex;align-items:center}
.fl{flex:1}.right{margin-left:auto}.g4{gap:4px}.g6{gap:6px}.g8{gap:8px}.g10{gap:10px}.g12{gap:12px}.g16{gap:16px}.g18{gap:18px}.g24{gap:24px}.mut{color:var(--mut)}.dim{color:var(--dim)}.text{color:var(--ink)}.small{font-size:12px}.medium{font-weight:550}.mono{font-family:var(--mono);letter-spacing:0}.green,.GET{color:#6ddd99}.POST,.gold{color:#edc768}.PATCH{color:#9bbdff}.DELETE,.red{color:#f18c80}.soft{color:#c6c6c6}
.top{height:34px;padding:0 13px 0 11px;color:var(--mut);font-weight:500}
.logo{width:18px;height:18px;display:flex;align-items:center;justify-content:center}
.vr{width:1px;height:15px;background:#3a3a3a}.dot{width:6px;height:6px;border-radius:3px;background:currentColor;display:inline-block;flex-shrink:0}
.shell{display:flex;height:866px;border:1px solid #282828;border-radius:10px;background:#161616;overflow:hidden}
.side{width:212px;height:100%;display:flex;flex-direction:column;flex-shrink:0;background:#141414;border-right:1px solid var(--edge)}
.tabs{display:flex;align-items:center;height:34px;flex-shrink:0;border-bottom:1px solid var(--edge);gap:18px;font-weight:500;color:var(--mut)}
.tabs .nav{gap:6px;height:100%;position:relative}
.sel{color:var(--ink)}.nav.sel:after{content:'';position:absolute;left:0;right:0;bottom:-1px;height:1px;background:#e5e5e5}
.side .tabs{padding:0 10px;gap:13px}
.filter{height:27px;margin:8px 8px 6px;padding:0 9px;background:#1b1b1b;border:1px solid #353535;border-radius:6px;color:#909090;gap:8px}
.key{display:inline-flex;align-items:center;justify-content:center;border:1px solid #393939;border-radius:4px;background:#242424;height:18px;min-width:17px;padding:0 4px;font-size:11px;line-height:1;color:#aaa}
.tree{position:relative;margin:0 5px}.item{height:28px;gap:6px;border-radius:5px;color:#c1c1c1;padding-right:9px}
.item svg{color:var(--mut)}.item.root{padding-left:5px;color:#dfdfdf;font-weight:530}
.item.folder{padding-left:20px}.item.req{padding-left:36px;gap:8px}.item.chosen{background:#2b2b2b;color:white;font-weight:500}
.rail{position:absolute;width:1px;background:#2d2d2d;top:28px;left:11px}.rail.sub{left:26px;top:56px}
.verb{font:600 11px/1 var(--mono);letter-spacing:.08px}.req .verb{width:41px;text-align:right}
.gap{height:5px}
.foot{margin-top:auto;border-top:1px solid #2d2d2d;color:#bababa;padding:4px 10px}.foot .row{height:28px;gap:7px}
.work{flex:1;min-width:0;display:flex;flex-direction:column}
.requests{height:34px;background:#121212;display:flex;align-items:center;border-bottom:1px solid var(--edge)}
.reqtab{padding:0 12px;gap:8px;height:100%;border-right:1px solid var(--edge);font-weight:500;color:#aaa}
.reqtab.current{height:34px;background:#191919;color:#f7f7f7;position:relative;top:.5px;border-top:1px solid #ebebeb}
.reqtab svg{color:#aaa;margin-left:7px}.reqtab .dot{margin-left:7px;width:6px;height:6px}
.pad{padding:0 14px}.bread{height:38px;gap:7px;color:var(--mut)}.bread .sep{color:#626262;margin:0 2px}
.btn{background:#242424;color:#eaeaea;border:1px solid #393939;border-radius:6px;height:25px;padding:0 8px;gap:7px;font-weight:500;justify-content:center}
.url{height:34px;border:1px solid #404040;flex:1;background:#1d1d1d;border-radius:7px}
.method{height:100%;padding:0 10px 0 12px;gap:11px;font-size:13px;font-weight:600;border-right:1px solid #393939}.method svg{color:#aaa}
.path{margin-left:10px;color:#ddd;font-size:13px}.variable{color:#b8c8fc;background:#292c38;border-radius:4px;padding:2px 4px}
.action{height:34px;border-radius:7px;width:96px;background:#f4f4f4;justify-content:center;color:#141414;font-weight:600;font-size:13px;gap:10px}
.action.inactive{color:#8b8b8b;background:#303030}.action.cancel{background:#292929;border:1px solid #4b4b4b;color:#f4f4f4;gap:10px}.stop{width:10px;height:10px;background:#eaeaea;border-radius:2px}
.sections{height:35px;gap:19px;padding-top:1px}
.chip{height:17px;min-width:17px;font-size:11px;padding:0 4px;justify-content:center;background:#303030;border-radius:4px;color:#c4c4c4}
.form{padding:8px 0 9px}
.grid{border:1px solid #353535;border-radius:6px;overflow:hidden}
.gridrow{display:grid;grid-template-columns:34px 28% 29% auto 34px;height:28px;border-top:1px solid #303030}
.gridrow.head{height:26px;border-top:0;background:#202020;color:#aaa;font-size:12px;font-weight:500}
.cell{padding:0 10px;border-left:1px solid #303030}
.cell:first-child,.cell:last-child{justify-content:center;padding:0;border:none}
.box{width:14px;height:14px;border:1px solid #515151;border-radius:4px;justify-content:center}
.box.on{background:#e1e1e1;border-color:#e1e1e1;color:#171717}
.box.some{color:#ccc}
.box.some>span{height:1px;width:7px;background:currentColor}
.rule{height:1px;background:#3b3b3b;justify-content:center;display:flex;align-items:center}
.handle{width:34px;height:3px;background:#666;position:relative;z-index:1;border-radius:9px}
.rhead{height:34px;gap:18px}.status{font-size:12px;gap:7px}
.title{font-size:13px;font-weight:550}.metrics{gap:12px}
.result{display:flex;flex:1;min-height:0}.payload{flex:1;min-width:0;overflow:hidden}.tools{height:36px;padding:0 14px}
.switch{background:#121212;border:1px solid #313131;border-radius:6px;padding:2px;font-size:12px;gap:1px}
.switch>span{display:block;padding:1px 8px;line-height:17px;color:#949494}
.switch>.on{background:#313131;border-radius:4px;color:#f4f4f4}
.code{font:400 13px/19px var(--mono);color:#c5c5c5;letter-spacing:0;position:relative}
.line{display:flex;white-space:pre;height:19px}
.ln{width:40px;padding-right:9px;text-align:right;flex-shrink:0;color:#737373;font-size:12px}
.json{padding-left:10px;border-left:1px solid #2c2c2c}.jkey{color:#b1caff}.jstr{color:#b5d69b}.jnum{color:#efc17c}.jbool{color:#d6acf0}
.inspector{width:290px;padding:14px;border-left:1px solid #303030;background:#171717}
.inspector .info{color:#aaa;font-size:12px;margin-top:6px}
.hist{height:48px;display:flex;gap:4px;align-items:end;margin-top:15px;padding-bottom:1px;border-bottom:1px solid #454545}
.hist div{background:#434343;border-radius:1px 1px 0 0;flex:1}.hist .last{background:#69d798}
.axis{margin:7px 0 17px;color:#999;font-size:11px}.hr{height:1px;background:var(--edge)}
.details{margin:17px 0 9px}
.meta{height:29px;font-size:12px;color:var(--mut)}.meta .right{color:#dbdbdb}
.center{display:flex;justify-content:center;align-items:center;flex-direction:column;width:100%;height:100%;padding-bottom:44px;gap:7px}
.big{font-size:15px;font-weight:550}
.loader{display:flex;align-items:center;height:42px;gap:4px;margin-bottom:7px}.loader span{width:4px;border-radius:1px;background:#aaa}
.form .tools{padding:0;height:25px;margin-bottom:7px}.form .ln{width:34px}
.field{display:flex;align-items:center;height:29px;border-radius:6px;background:#1e1e1e;border:1px solid #404040;padding:0 11px;gap:8px}
.error{border-color:#985c50;background:#221a19}
.warning{color:#f4aa94}.warn{gap:5px;font-size:12px;margin-top:5px}
.authgrid{display:grid;grid-template-columns:178px 1fr;gap:13px}
.label{font-weight:510;font-size:12px;color:#ccc;margin:0 0 5px}
.veil{position:absolute;z-index:5;inset:0;background:rgba(0,0,0,.62);display:flex;align-items:center;justify-content:center}
.modal{background:#1c1c1c;border:1px solid #414141;border-radius:11px;width:700px;box-shadow:0 24px 80px #0009;overflow:hidden}
.modalhd{height:40px;padding:0 15px;border-bottom:1px solid #363636}
.envtree{width:183px;flex-shrink:0;padding:13px 10px;background:#181818;border-right:1px solid #343434}
.envitem{padding:0 11px;gap:9px;height:28px;color:#bcbcbc}.envitem.on{background:#2b2b2b;border-radius:5px;color:#f3f3f3}
.editvar{flex:1;padding:14px 16px}.editvar .field{background:#171717}
"""
css += """
.railnav{background:#111;border-right:1px solid #2e2e2e;width:38px;flex-shrink:0;display:flex;align-items:center;flex-direction:column;color:#959595;padding:3px 0 5px;gap:3px}
.railbtn{height:29px;width:29px;display:flex;align-items:center;justify-content:center;border-radius:6px}
.railbtn.on{background:#2b2b2b;color:#efefef}
.railnav .grow{margin-top:auto}
"""
def shell(post,err):
    node = "Create user" if post else "List users"
    env = "Staging" if err else "Local"
    envcolor = "gold" if err else "green"
    top = f'''<div class="row top g16">
    <div class="logo"><svg width="18" height="18" viewBox="0 0 18 18"><path fill="#efefef" fill-rule="evenodd" d="M2 2H16V16H12V6H6V12H10V16H2ZM8 8H10V10H8Z"/></svg></div>
    <div class="vr"></div><div class="row g8 text">{i("panel",16)} Personal workspace {i("down",12)}</div>
    <div class="right row g8">{i('search',14)} Search <span class="key">Ctrl K</span></div><div class="vr"></div>
    <div class="row g8">{i("local",15)} On this device</div>{i("settings",16)}</div>'''
    group = lambda title,opened=False: f'''<div class="item root">{i("down" if opened else "next",13)}{i("collection",16)}{title}<span class="right dim">{i("dots",14) if opened else ""}</span></div>'''
    folder = lambda title,opened=False: f'''<div class="item folder">{i("down" if opened else "next",13)}{i("folder-open" if opened else "folder",15)}{title}</div>'''
    req = lambda verb, title: f'''<div class="item req {"chosen" if node==title else ""}"><span class="verb {verb}">{verb}</span>{title}{"<div class='right'>"+i("dots",14)+"</div>" if node==title else ""}</div>'''
    tree = group("Accounts",True)+folder("Users",True)+req("GET","List users")+req("GET","Get user")+req("POST","Create user")+req("PATCH","Update user")+req("DELETE","Delete user")+folder("Sessions")+folder("Teams")+folder("Invites")+'<div class="gap"></div>'+group("Payments")+group("Notifications")+group("Webhooks")
    rail = f'''<div class="railnav"><div class="railbtn on">{i("collection",18)}</div><div class="railbtn">{i('sliders',18)}</div><div class="railbtn">{i('history',18)}</div><div class="railbtn grow">{i("terminal",17)}</div></div>'''
    side = f'''<div class="side">
    <div class="tabs"><span class="nav sel">Collections</span><span class="nav">History</span><div class="right row g12">{i("import",15)}{i("plus",17)}</div></div>
    <div class="row filter">{i("search",14)} Filter requests <span class="key right">/</span></div>
    <div class="tree"><div class="rail" style="height:238px"></div><div class="rail sub" style="height:126px"></div>{tree}</div>
    <div class="foot"><div class="row">{i("sliders")} Environments <div class="right row g6 small mut"><span class="dot {envcolor}"></span>{env}</div></div></div></div>'''
    tab = lambda verb, title: f'''<div class="row reqtab {"current" if title==node else ""}"><span class="verb {verb}">{verb}</span>{title}{"<span class='dot soft'></span>" if title=="Create user" else i("x",13)}</div>'''
    tabs = f'''<div class="requests">{tab("GET","List users")}{tab("POST","Create user")}{tab("GET","List teams")}<div style="margin-left:15px" class="dim">{i('plus',16)}</div>
    <div class="row right g10 mut" style="margin-right:20px"><span class="dot {envcolor}"></span><span class="text">{env}</span>{i('down',13)}</div></div>'''
    crumb = f'''<div class="row bread">{i("collection",16)} Accounts <span class="sep">/</span> Users <span class="sep">/</span> <span class="text title">{node}</span>
    <div class="right row g16"><div class="btn">{i("save",14)} Save</div>{i("code",16)}{i("dots",16)}</div></div>'''
    verb = "POST" if post else "GET"
    query = '' if post else '<span class="mut">?</span>limit<span class="mut">=</span>10<span class="mut">&amp;</span>role<span class="mut">=</span>member'
    action = '<div class="action cancel"><span class="stop"></span>Cancel</div>' if post else f'''<div class="action {"inactive" if err else ""}">Send {i('arrow',16)}</div>'''
    url = f'''<div class="row g10"><div class="row url"><div class="method mono {verb}">{verb}{i("down",13)}</div><div class="mono path"><span class="variable">{{{{base_url}}}}</span>/users{query}</div></div>{action}</div>'''
    def nav(title,sel,addon=""):
        return f'<div class="nav {"sel" if sel else ""}">{title}{addon}</div>'
    sect = f'''<div class="tabs sections">{nav("Params",not post and not err,'<span class="chip">2</span>' if not post else '')}{nav("Authorization",err,'<span class="warning">'+i("warn",14)+'</span>' if err else '<span class="dot green"></span>')}{nav("Headers",False,'<span class="chip">3</span>')}{nav("Body",post,'<span class="dot green"></span>' if post else '')}<div class="right row g6 small">{i("sliders",14)} Settings</div></div>'''
    return top+'<div class="shell">'+rail+side+'<div class="work">'+tabs+'<div class="pad">'+crumb+url+sect

def params():
    rows = [("Key","Value","Description"),("limit","10","Results per page"),("role","member","Filter by role"),("cursor","usr_0042","Start after this user"),("Key","Value","Description")]
    out = '<div class="grid">'
    for n,(k,v,d) in enumerate(rows):
        check = '<div class="box some"><span></span></div>' if n==0 else f'<div class="box on">{i("check",11)}</div>' if n in [1,2] else '<div class="box"></div>'
        cls = 'head' if n==0 else 'dim' if n>2 else 'text'
        out += f'''<div class="gridrow {cls}"><div class="cell">{check}</div><div class="cell {'mono' if n in [1,2,3] else ''}">{k}</div><div class="cell {'mono' if n in [1,2,3] else ''}">{v}</div><div class="cell {'mut' if n in [1,2] else ''}">{d}</div><div class="cell dim">{i("dots",14) if n in [1,2,3] else ""}</div></div>'''
    return out+'</div>'

def code(src):
    out='<div class="code">'
    for n,line in enumerate(src.splitlines(),1):
        def color(m):
            token=m.group()
            klass='jkey' if m.end()<len(line) and line[m.end()]==':' else 'jstr' if token.startswith('"') else 'jbool' if token in ['false','true','null'] else 'jnum'
            return f'<span class="{klass}">{escape(token)}</span>'
        txt=re.sub(r'"[^"]*"|true|false|null|\d+',color,line)
        out+=f'<div class="line"><div class="ln">{n}</div><div class="json">{txt}</div></div>'
    return out+'</div>'

def payload():
    return f'''<div class="row tools g12"><div class="btn mono small">JSON {i("down",12)}</div><span class="mut small">application/json</span>
    <div class="right row g18 mut">{i("search")}{i("wrap")}{i("copy")}<div class="btn small">Format</div></div></div>'''+code('''{
  "name": "Eli Morgan",
  "email": "eli@example.test",
  "role": "member",
  "active": true,
  "team_id": "team_012"
}''')

def auth():
    return f'''<div class="authgrid"><div><div class="label">Auth type</div><div class="field">Bearer token <span class="right">{i("down",13)}</span></div></div>
    <div><div class="label">Token</div><div class="field error mono"><span class="warning">{{{{api_token}}}}</span><span class="right warning">{i("warn")}</span></div>
    <div class="warn warning">No value for <span class="mono">api_token</span> in Staging.</div><div class="row g16" style="margin-top:10px"><div class="btn">{i("key",14)} Set secret</div><div class="mut">Switch environment</div></div>
    </div></div>'''

def response(post,err,inspect):
    if post or err:
        head = f'''<div class="tabs rhead pad"><span class="title text">Response</span><div class="row right g8 small">{'Not sent' if err else i('clock',14)+' 1.84 s'}</div></div>'''
        icon = f'''<div class="warning" style="margin-bottom:11px">{i("lock",27)}</div>''' if err else '<div class="loader">'+''.join(f'<span style="height:{h}px;opacity:{o}"></span>' for h,o in [(8,.3),(14,.4),(24,.8),(31,1),(18,.6),(11,.45),(7,.3)])+'</div>'
        label = 'Set the missing token to send' if err else 'Waiting for a response'
        sub = 'This request needs a Bearer token for Staging.' if err else 'POST /users &nbsp; · &nbsp; Local &nbsp; · &nbsp; 30 s timeout'
        return head+f'''<div class="result"><div class="center">{icon}<div class="big">{label}</div><div class="mut">{sub}</div></div></div>'''
    head = f'''<div class="tabs rhead pad"><span class="nav sel">Body</span><span class="nav">Headers <span class="chip">7</span></span>
      <div class="row metrics right">
      <div class="status green medium">{i("circle",15)}200 OK</div><div class="vr"></div><span class="small soft">128 ms</span><div class="vr"></div><span class="small soft">409 B</span><div class="vr"></div><span class="text" style="opacity:{1 if inspect else 0.72}">{i("right",16)}</span>{i("expand",15)}</div></div>'''
    tools = f'''<div class="row tools g16"><div class="switch"><span class="on">Pretty</span><span>Raw</span></div><span class="row g6 small soft">JSON {i("down",12)}</span>
      <div class="right row mut g18">{i("search")}{i("wrap")}{i("copy")}</div></div>'''
    json=code('''{
  "data": [
    {
      "id": "usr_0001",
      "name": "Mira Lee",
      "email": "mira.lee@example.test",
      "role": "member",
      "active": true,
      "teams": ["Design systems", "Developer experience"],
      "created_at": "2026-04-16T09:12:34Z"
    },
    {
      "id": "usr_0002",
      "name": "Noah Park",
      "email": "noah.park@example.test",
      "role": "member",
      "active": true,
      "teams": ["Infrastructure", "Developer experience"],
      "created_at": "2026-05-03T12:18:20Z"
    }
  ],
  "total": 2,
  "next_cursor": null
}''')
    bars=[18,23,20,24,31,17,18,19,21,27,30,32,26,21,20,17,18,14,19,26,28,21,24,31,40,28,26,18,16,14,18,15,24,19,16,14,18,22,24,20]
    chart=''.join(f'<div class="{"last" if n==39 else ""}" style="height:{h}px"></div>' for n,h in enumerate(bars))
    data=[('Request','GET /users'),('Environment','Local'),('Protocol','HTTP/2'),('Content type','application/json'),('Encoding','UTF-8')]
    meta=''.join(f'<div class="row meta">{k}<span class="right mono">{v}</span></div>' for k,v in data)
    aside=f'''<div class="inspector"><div class="row title">Response time <span class="right green">128 ms</span></div><div class="info">Last 40 requests</div><div class="hist">{chart}</div>
    <div class="row axis">Min 90 ms<span class="right">Max 256 ms</span></div><div class="hr"></div>
    <div class="row title details">Details</div>{meta}</div>'''
    return head+f'<div class="result"><div class="payload">{tools}{json}</div>{aside if inspect else ""}</div>'

def modal():
    return f'''<div class="veil"><div class="modal">
    <div class="modalhd row title">Environments<div class="right mut">{i("x",17)}</div></div>
    <div style="display:flex"><div class="envtree"><div class="row envitem"><span class="dot green"></span>Local</div><div class="row envitem on"><span class="dot gold"></span>Staging</div><div class="hr" style="margin:12px 5px"></div>
    <div class="row envitem small">{i("plus",14)} Add environment</div></div><div class="editvar">
    <div class="row title g8">Staging <span class="right dim">{i("dots")}</span></div>
    <div class="row label" style="margin-top:12px">base_url <span class="right dim">Text</span></div>
    <div class="field mono">https://staging.example.test/v1</div>
    <div class="row label" style="margin-top:10px">api_token <span class="right row g4 mut">{i("lock",13)} Secret</span></div>
    <div class="field" style="border-color:#bbb;letter-spacing:1.6px">••••••••••••••••••••••<div style="height:16px;width:1px;background:#eee"></div><span class="right mut">{i("eye",16)}</span></div>
    <div class="row small g8 mut" style="margin-top:8px">{i("lock",13)} Stored in your system keyring. Excluded from exports.</div>
    <div class="row g8" style="margin-top:16px"><div class="btn right">Cancel</div><div class="btn" style="background:#f4f4f4;color:#151515;border-color:#eee">Save changes</div></div>
    </div></div></div></div>'''

for n,name in enumerate(["01-list-users","02-create-user","03-missing-token","04-environments","05-inspector"]):
    post = n==1
    err = n in (2,3)
    body=shell(post,err)+'<div class="form">'+(payload() if post else auth() if err else params())+'</div></div><div class="rule"><div class="handle"></div></div>'+response(post,err,n==4)+'</div></div>'+(modal() if n==3 else '')
    frame=f'<style>{css}</style><div class="api">{body}</div>'
    (OUT/(name+'.html')).write_text('<!doctype html><html lang="en"><head><meta charset="utf-8"><title>'+name+'</title></head><body>'+frame+'</body></html>')
