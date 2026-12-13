// Feed the --nocapture output of the perihelion integration test on stdin
// with ROVE_TEST_EFFECT_FRAMES=1. No server or downloaded assets.
const assert=require('node:assert/strict');
const fs=require('node:fs'),path=require('node:path');
const {chromium}=require('playwright-core');
const frames=JSON.parse(fs.readFileSync(0,'utf8').match(/ROVE_TEST_EFFECT_FRAMES (\[.*\])/)[1]);
const output=process.argv[2];
if(output)assert.ok(output.endsWith('.png')&&!fs.existsSync(output),'choose an unused .png name');
assert.equal(frames.length,3);
async function run(){
    const browser=await chromium.launch({headless:true});
    try {
        const page=await browser.newPage({viewport:{width:800,height:600}});
        const errors=[];
        page.on('pageerror',e=>errors.push(e.message));
        page.on('console',msg=>{if(msg.type()==='error')errors.push(msg.text().slice(0,550));});
        await page.route('**/*',r=>{errors.push('unexpected network request');return r.abort();});
        await page.setContent('<style>*{margin:0}#world,#overlay{position:absolute;inset:0}canvas{display:block}#world canvas{width:100%;height:100%}</style><div id="world"></div><div id="overlay"></div>');
        await page.addScriptTag({path:path.resolve(__dirname,'../ui/world-viewer.js')});

        for(const forceSoftware of [true,false]){
            const result=await page.evaluate(async ({frames,forceSoftware})=>{
                const root=document.getElementById('world'),overlay=document.getElementById('overlay');
                const requests=[];
                const noFetch=()=>{requests.push('unexpected asset');return null;};
                const viewer=RoveWorld.mount(root,{forceSoftware,loadAsset:noFetch});
                viewer.setMode('script');
                const gui=new RoveWorld.GuiEffects(overlay,noFetch);
                const canvas=root.querySelector('canvas'),probe=document.createElement('canvas');
                probe.width=800;probe.height=600;
                const ctx=probe.getContext('2d',{willReadFrequently:true});
                const step=()=>new Promise(done=>requestAnimationFrame(done));
                const pixels=()=>{
                    ctx.clearRect(0,0,800,600);
                    ctx.drawImage(canvas,0,0,800,600);
                    return ctx.getImageData(0,0,800,600).data;
                };
                const metrics=data=>{
                    let cyan=0,red=0,gold=0,nonBlack=0;
                    for(let i=0;i<data.length;i+=4){
                        const r=data[i],g=data[i+1],b=data[i+2];
                        if(g>95&&b>130&&r<g*.85)cyan++;
                        if(r>134&&b<r*.8)red++;
                        if(r>175&&g>126&&b<g*.91)gold++;
                        if(b>5)nonBlack++;
                    }
                    return {cyan,red,gold,nonBlack};
                };
                const show=frame=>{viewer.frame(frame);gui.update(frame);};
                show(frames[0]);
                let initial;
                for(let i=0;i<90;i++){
                    await step();
                    initial=pixels();
                    if(metrics(initial).red>3000&&overlay.querySelector('canvas')&&viewer.stats.pending===0)break;
                }
                const layer=overlay.querySelector('canvas');
                show(frames[1]);
                for(let i=0;i<4;i++)await step();
                const final=pixels(),stats=metrics(final);
                let changed=0;
                for(let i=0;i<final.length;i+=4)if(Math.abs(final[i]-initial[i])+Math.abs(final[i+1]-initial[i+1])>58)changed++;
                const sky=overlay.querySelector('canvas');
                let stars=0;
                if(sky){
                    const rgba=sky.getContext('2d').getImageData(0,0,sky.width,sky.height).data;
                    for(let i=3;i<rgba.length;i+=4)if(rgba[i]>64)stars++;
                }
                window.testClear=async()=>{
                    show(frames[2]);
                    for(let i=0;i<4;i++)await step();
                    const clear=metrics(pixels());
                    gui.clear();viewer.dispose();
                    return {clear,children:overlay.children.length+root.children.length};
                };
                return {backend:viewer.backend,initial:metrics(initial),stats,changed,stars,
                    reused:layer===sky,layers:overlay.children.length,requests};
            },{frames,forceSoftware});
            if(output&&!forceSoftware)await page.screenshot({path:output});
            const blank=await page.evaluate(()=>window.testClear());
            console.log(JSON.stringify({...result,...blank}));
            assert.deepEqual(errors,[]);
            assert.equal(result.backend,forceSoftware?'software':'webgl');
            assert.deepEqual(result.requests,[]);
            assert.equal(result.layers,1);
            assert.equal(result.reused,true);
            assert.ok(result.stars>125);
            assert.ok(result.stats.red>3000&&result.stats.cyan>100&&result.stats.gold>100);
            assert.ok(result.changed>125);
            assert.equal(blank.clear.red+blank.clear.cyan,0);
            assert.equal(blank.children,0);
        }
    } finally { await browser.close(); }
}
run().catch(e=>{console.error(e);process.exitCode=1;});
