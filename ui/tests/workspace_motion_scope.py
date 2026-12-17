"""Actual Rust/WASM chat navigation with trusted events; inspect styles, not latency."""
import json
import os
import tempfile
from pathlib import Path

from playwright.sync_api import expect,sync_playwright
from browser import connect,digest,isolated,options,service
from palette_duplicate_labels import seed

FIRST="Motion witness: prior chat"
SECOND="Motion witness: opened chat"
OBSERVE="""target => {
 const surface = document.getElementById('conversation');
 const title = document.getElementById('mission-title');
 const states=[];
 function style(n) {
  const s = getComputedStyle(n);
  return {opacity:s.opacity, transform:s.transform, animation:s.animationName,
      transition:s.transitionDuration, visibility:s.visibility};
 }
 function sample(phase) {
  const selected=document.querySelector('#chat-list .row[aria-current=true]');
  const chat=surface.querySelector('#chat-history');
  const bubble=chat?.querySelector('.objective');
  const r=bubble?.getBoundingClientRect();
  return {phase,title:title.textContent,selected:selected?.textContent.trim(),
    hasCorrectBubble:bubble?.textContent.trim()===target,
    bubbleHasBounds:!!r&&r.width>0&&r.height>0,
    styles:[surface,chat,bubble].filter(Boolean).map(style),
    marker:selected&&getComputedStyle(selected,'::before').animationName,
    markerDuration:selected&&getComputedStyle(selected,'::before').animationDuration};
 }
 window.navMotion = {states,events:[],trusted:null};
 const ctrl=new AbortController();
 let observer;
 document.addEventListener('click',e=>{
   if(e.target.closest('#chat-list .row')?.textContent.trim()===target)
     window.navMotion.trusted=e.isTrusted;
 },{capture:true,signal:ctrl.signal});
 document.addEventListener('animationstart',e=>{
   window.navMotion.events.push([e.animationName,e.pseudoElement,e.target.id]);
 },{signal:ctrl.signal});
 observer=new MutationObserver(()=>{
   if(title.textContent!==target)return;
   observer.disconnect();
   states.push(sample('first readback DOM'));
   requestAnimationFrame(()=>states.push(sample('first rAF opportunity')));
   setTimeout(()=>{states.push(sample('after decorative dwell')); ctrl.abort()},190);
 });
 observer.observe(surface,{childList:true});
};"""

def check(page, mode, colors, device, target, wanted):
 page.emulate_media(reduced_motion=mode,forced_colors=colors)
 assert (page.locator('html').get_attribute('data-app-motion') or 'system') == device
 enabled=mode=="no-preference" and colors=="none" and device=="system"
 page.evaluate(OBSERVE,target)
 page.locator("#chat-list").get_by_role("button",name=target,exact=True).click()
 page.wait_for_function("() => window.navMotion?.states.length === 3",timeout=2000)
 observation=page.evaluate("window.navMotion")
 assert observation["trusted"] is True
 for state in observation["states"]:
  assert state["title"]==state["selected"]==target
  assert state["hasCorrectBubble"] and state["bubbleHasBounds"]
  assert len(state["styles"])==3
  for row in state["styles"]:
   assert row==dict(opacity="1",transform="none",animation="none",transition="0s",visibility="visible"),row
  assert state["marker"] == "none",state
  assert state["markerDuration"] == "0s",state
 assert not observation["events"],observation

 transforms={}
 for name, selector, icon_selector in (
    ('workspace',' #project-actions','.icon:last-child'),
    ('refresh','#workspace-header [data-action=refresh]','.icon'),
 ):
  launcher=page.locator(selector.strip())
  launcher.hover()
  b=launcher.bounding_box()
  page.wait_for_timeout(180)
  assert launcher.bounding_box()==b
  transform=launcher.locator(icon_selector).evaluate("e=>getComputedStyle(e).transform")
  expected=(not wanted and enabled)
  assert (transform!='none')==expected,(name,transform,expected)
  transforms[name]=transform
 launcher=page.locator("#quick-switch-rail")
 launcher.click()
 dialog=page.locator("#mission-search")
 expect(dialog.locator("#search")).to_be_focused()
 expect(dialog).to_be_in_viewport(ratio=0.98)
 style=dialog.evaluate("""e=>{const s=getComputedStyle(e), b=getComputedStyle(e,'::backdrop');
 return {opacity:s.opacity,overlay:b.animationName,duration:b.animationDuration,animateSurface:s.animationName}; }""")
 assert style["opacity"]=="1" and style["animateSurface"]=="none",style
 assert style["overlay"]==("backdrop-in" if enabled else "none"),style
 assert style["duration"]==(("0.1s" if wanted else "0.15s") if enabled else "0s"),style
 page.keyboard.press("Escape")
 expect(dialog).to_have_count(0)
 page.locator("#toggle-inspector").click()
 tab=page.locator("#detail-tab-tasks")
 tab.click()
 expect(tab).to_have_attribute("aria-pressed","true")
 panel=page.locator("#detail-content")
 expect(panel.get_by_role("heading",name="Tasks")).to_be_visible()
 marker=tab.evaluate("""e=>{const s=getComputedStyle(e,'::after');
 return {name:s.animationName,duration:s.animationDuration};}""")
 assert marker==dict(name="mark-current" if enabled else "none",
                    duration=("0.1s" if wanted else "0.15s") if enabled else "0s"),marker
 assert panel.evaluate("""e=>[e,e.parentElement].every(n=>{
  const s=getComputedStyle(n);return s.opacity==='1' && s.animationName==='none' && s.transform==='none';
 })""")
 page.locator("#inspector [data-action=inspect]").click()
 return dict(osMotion=mode,forcedColors=colors,deviceMotion=device,selection=observation,
             decorativeIconTransforms=transforms,dialog=style,inspectorMarker=marker)

def main():
 a=options()
 wanted=os.environ.get("DREAMING_EXPECT_LOCAL_MOTION","1")=="1"
 fixture=Path(os.environ["DREAMING_PROCESS_FIXTURE"]).resolve(strict=True)
 assert fixture.stem.replace("-","_").startswith("process_loopback_")
 with tempfile.TemporaryDirectory(prefix="dreaming-rail-motion-") as h,sync_playwright() as pw:
  home=Path(h)
  b=pw.chromium.launch(executable_path=a.chromium,headless=True,chromium_sandbox=True,
      env=isolated(home),args=["--disable-background-networking"])
  with service(a,home,process_fixture=fixture) as (origin,token):
   p=b.new_page(viewport={"width":1220,"height":690})
   errors=[]
   p.on("pageerror",lambda err:errors.append(str(err)))
   connect(p,origin,token)
   seed(p,FIRST,FIRST)
   seed(p,SECOND,SECOND)
   posts=[]
   p.on("request",lambda req:posts.append(req.method) if req.method=="POST" else None)
   observations=[check(p,*args,wanted=wanted) for args in [
       ("no-preference","none","system",FIRST),
       ("reduce","none","system",SECOND),
       ("no-preference","active","system",FIRST),
   ]]
   p.emulate_media(reduced_motion="no-preference",forced_colors="none")
   p.locator("#app-settings-open").click()
   settings=p.get_by_role("dialog",name="Settings")
   settings.get_by_role("radio",name="Reduce motion",exact=True).click()
   settings.get_by_role("button",name="Close",exact=True).click()
   observations.append(check(p,"no-preference","none","reduce",SECOND,wanted))
   assert not posts and not errors,(posts,errors)
  browser=b.version
  b.close()
 out=dict(revision=a.revision,browser=browser,wasm=digest(a.dist/"dreaming_web_bg.wasm"),
    css=digest(a.dist/"app.css"),server=digest(a.server),checks=observations,
    workspaceWrites=0,device="Linux Chromium not frame latency or Windows")
 (a.out/"cases.json").write_text(json.dumps(out,indent=2)+"\n")
 print("PASS: exact committed chat content visible at first observation; 4 preference contexts")
if __name__=="__main__":main()
