// Optional Chromium smoke test: pass the --nocapture output of
// ROVE_TEST_EDITABLE_FRAMES=1 cargo test --test offline_roblox_api
// editable_frames_follow_luau_edits on stdin. Requires playwright-core
// and a local Chromium installation. This script never starts a server.
const assert=require('node:assert/strict');
const fs=require('node:fs'),path=require('node:path');
const {chromium}=require('playwright-core');
const root=path.resolve(__dirname,'..');
const frames=JSON.parse(fs.readFileSync(0,'utf8').match(/ROVE_TEST_EDITABLE_FRAMES (\[.*\])/)[1]);
assert.equal(frames.length,4);

async function run(){
    const browser=await chromium.launch({headless:true});
    try{
        const page=await browser.newPage({viewport:{width:320,height:320}});
        const failures=[];
        page.on('pageerror',e=>failures.push(e.message));
        page.on('console',msg=>{if(msg.type()==='error')failures.push(msg.text().slice(0,300));});
        await page.route('**/*',route=>{failures.push('unexpected network request');return route.abort();});
        await page.setContent('<div id="world" style="width:240px;height:240px;position:relative"></div><div id="icon"></div>');
        for(const file of ['gui-image.js','world-viewer.js'])await page.addScriptTag({path:path.join(root,'ui',file)});
        for(const forceSoftware of [true,false]){
            const receipt=await page.evaluate(async({frames,forceSoftware})=>{
                const world=document.getElementById('world');
                const requests=[];
                const viewer=RoveWorld.mount(world,{forceSoftware,loadAsset:()=>{requests.push('asset');throw Error('unexpected request');}});
                viewer.setMode('script');
                const backend=viewer.backend;
                const canvas=world.querySelector('canvas'),entry={element:document.getElementById('icon')};
                const camera={frame:{$cframe:{position:[0,0,4],rotation:[1,0,0,0,1,0,0,0,1]}},fov:60};
                const probe=document.createElement('canvas');probe.width=probe.height=1;
                const ctx=probe.getContext('2d',{willReadFrequently:true});
                const sample=source=>{
                    ctx.clearRect(0,0,1,1);
                    ctx.drawImage(source,Math.floor(source.width/2),Math.floor(source.height/2),1,1,0,0,1,1);
                    return [...ctx.getImageData(0,0,1,1).data];
                };
                const seen=[],masked=[];
                try{
                    for(const [i,frame] of frames.entries()){
                        viewer.frame({...frame,camera});
                        if(frame.gui.length)RoveImage.apply(entry,frame.gui[0],null,()=>requests.push('receipt'),frame.localImages);
                        else RoveImage.clear(entry);
                        let center,icon,ok=false;
                        const until=performance.now()+3500;
                        while(performance.now()<until){
                            await new Promise(requestAnimationFrame);
                            center=sample(canvas);
                            const loader=entry.image?.variants.base?.loader;
                            icon=loader?.naturalWidth?sample(loader):null;
                            const expected=(p,n)=>p&&p[n]>75&&p[n]>p[2]*1.5&&p[n]>p[1-n]*1.5;
                            const painted=i===0?expected(center,0):i===1?expected(center,1):center[2]>center[0]&&center[2]>=center[1];
                            const displayed=i===3?!entry.element.children.length:expected(icon,i===0?0:1)&&entry.element.querySelector('svg use');
                            if(painted&&displayed){ok=true;break;}
                        }
                        seen.push({i,ok,center,icon});
                    }
                    // Isolate emission in darkness. Use real red and green
                    // PNGs from the fixture as full and zero red-channel masks.
                    const id=frames[0].gui[0].localImage;
                    const black={$color3:[0,0,0]};
                    const lighting={ClockTime:0,Brightness:0,Ambient:black,OutdoorAmbient:black,GlobalShadows:false};
                    const part=structuredClone(frames[0].parts[0]);
                    delete part.mesh.localTexture;
                    const colorId='local:editable:999';
                    const appearance={emissiveTint:{$color3:[0,1,0]},emissiveStrength:1,localMaps:{emissive:id}};
                    part.appearance=appearance;
                    for(const [mask,albedo,bright] of [[0,null,true],[1,null,false],[0,1,true],[0,0,false]]){
                        const localImages={...frames[mask].localImages};
                        if(albedo!==null){
                            localImages[colorId]=frames[albedo].localImages[id];
                            appearance.localMaps.color=colorId;
                        }
                        viewer.frame({...frames[0],parts:[part],lighting,camera,localImages});
                        let pixel,consecutive=0;
                        const until=performance.now()+3000;
                        while(performance.now()<until&&consecutive<3){
                            await new Promise(requestAnimationFrame);
                            pixel=sample(canvas);
                            // ACES filmic compresses linear (0,1,0) into
                            // sRGB (147,228,89); software only applies sRGB.
                            const expected=bright?(backend==='webgl'?[147,228,89]:[0,255,0]):[0,0,0];
                            const good=expected.every((v,i)=>Math.abs(pixel[i]-v)<=5);
                            consecutive=good?consecutive+1:0;
                        }
                        masked.push({mask,albedo,bright,pixel,ok:consecutive>=3});
                    }
                    if(backend!==viewer.backend)throw Error('Renderer changed during smoke test');
                }finally{viewer.dispose();entry.element.replaceChildren();}
                return {backend,requests,seen,masked,remaining:world.children.length};
            },{frames,forceSoftware});
            console.log(JSON.stringify(receipt));
            assert.equal(receipt.remaining,0);
            assert.deepEqual(receipt.requests,[]);
            assert.deepEqual(failures,[]);
            assert.ok(receipt.seen.every(f=>f.ok),'pixel mismatch: '+receipt.backend);
            assert.ok(receipt.masked.every(f=>f.ok),'masked light mismatch: '+receipt.backend);
        }
    }finally{await browser.close();}
}
run().catch(err=>{console.error(err);process.exitCode=1;});
