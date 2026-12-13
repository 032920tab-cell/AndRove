// Frame-local mesh and image packets are not downloadable asset references.
// Reuse decoded data across frames. Drop geometry and GPU textures as soon
// as the last visible user goes away, including during an asynchronous decode.
import * as T from 'three';

function bytes(data) {
    const raw=atob(data),out=new Uint8Array(raw.length);
    for(let i=0;i<raw.length;i++)out[i]=raw.charCodeAt(i);
    return out;
}

function decodeMesh(data) {
    // 3 corners per triangle, each xyz | normal | uv (f32 LE) | rgba8.
    if(!data.length||data.length>448*1024||data.length%144)return null;
    const buf=bytes(data);
    if(!buf.length||buf.length%108)return null;
    const view=new DataView(buf.buffer),count=buf.length/36;
    const attributes=new Float32Array(count*8),colors=new Uint8Array(count*4);
    let translucent=false;
    for(let i=0;i<count;i++){
        for(let j=0;j<8;j++){
            const n=view.getFloat32(i*36+j*4,true);
            if(!Number.isFinite(n)||Math.abs(n)>1e8)return null;
            attributes[i*8+j]=n;
        }
        colors.set(buf.subarray(i*36+32,i*36+36),i*4);
        if(colors[i*4+3]!==255)translucent=true;
    }
    const geometry=new T.BufferGeometry(),buffer=new T.InterleavedBuffer(attributes,8);
    geometry.setAttribute('position',new T.InterleavedBufferAttribute(buffer,3,0));
    geometry.setAttribute('normal',new T.InterleavedBufferAttribute(buffer,3,3));
    geometry.setAttribute('uv',new T.InterleavedBufferAttribute(buffer,2,6));
    geometry.setAttribute('color',new T.BufferAttribute(colors,4,true));
    geometry.userData.editable=true;
    geometry.userData.translucent=translucent;
    geometry.computeBoundingBox();
    geometry.computeBoundingSphere();
    return geometry;
}

async function decodeImage(data) {
    if(data.length>320*1024||!data.startsWith('iVBORw0KGgo'))return null;
    const png=bytes(data);
    if(png.length<33)return null;
    const view=new DataView(png.buffer),w=view.getUint32(16),h=view.getUint32(20);
    if(view.getUint32(12)!==0x49484452||!w||!h||w>1024||h>1024)return null;
    const bitmap=await createImageBitmap(new Blob([png],{type:'image/png'}));
    try {
        if(bitmap.width!==w||bitmap.height!==h)return null;
        const canvas=document.createElement('canvas');
        canvas.width=w;canvas.height=h;
        const context=canvas.getContext('2d');
        context.drawImage(bitmap,0,0);
        const pixels=context.getImageData(0,0,w,h).data;
        const texture=new T.DataTexture(pixels,w,h);
        for(let i=3;i<pixels.length;i+=4)if(pixels[i]!==255){
            texture.userData.translucent=true;
            break;
        }
        texture.colorSpace=T.SRGBColorSpace;
        // Editable UV (0,0) and WritePixelsBuffer both start at the top left.
        texture.flipY=false;
        texture.magFilter=T.LinearFilter;texture.minFilter=T.LinearFilter;
        texture.needsUpdate=true;
        return texture;
    } finally {bitmap.close();}
}

export class EditableAssets {
    constructor(onChange=()=>{}) {
        this.entries=new Map();
        this.onChange=onChange;
        this.frame=0;
        this.bytes=0;
    }
    begin(){this.frame++;}
    get(kind,table,id) {
        if(typeof id!=='string'||!/^local:editable:\d+$/.test(id)||!Object.hasOwn(table||{},id))return null;
        const data=table[id];
        if(typeof data!=='string'||!data||data.length>448*1024)return null;
        const key=kind+':'+id;
        let entry=this.entries.get(key);
        if(!entry){
            if(this.entries.size>=512)return null;
            entry={value:null,data:null,size:0};
            this.entries.set(key,entry);
        }
        entry.frame=this.frame;
        if(data===entry.data)return entry.value;
        entry.data=data;
        if(kind==='mesh'){
            entry.value?.dispose();
            try{entry.value=decodeMesh(data);}catch{entry.value=null;}
        }else if(!entry.pending){
            void this.load(key,entry);
        }
        return entry.value;
    }
    // Mesh UVs and generated planes have opposite vertical conventions.
    // A texture may also be reused as a linear normal map or a red-channel
    // mask. Decode the source PNG once, and never mutate a shared sampler.
    texture(table,id,channel='color',flipY=false) {
        const main=this.get('image',table,id);
        if(!main||channel==='color'&&!flipY)return main;
        const entry=this.entries.get('image:'+id);
        const format=channel==='color'?'color':channel==='normal'?'normal':'mask';
        const key=format+':'+flipY;
        if(entry.variants?.has(key))return entry.variants.get(key);
        const {width,height,data}=main.image;
        let pixels=data;
        if(format==='mask'){
            if(!entry.mask){
                if(this.bytes+data.byteLength>32*1024*1024)return null;
                entry.mask=new Uint8Array(data.length);
                for(let i=0;i<data.length;i+=4){
                    entry.mask[i]=entry.mask[i+1]=entry.mask[i+2]=data[i];
                    entry.mask[i+3]=255;
                }
                entry.size+=data.byteLength;
                this.bytes+=data.byteLength;
            }
            pixels=entry.mask;
        }
        const texture=new T.DataTexture(pixels,width,height);
        texture.colorSpace=format==='color'?T.SRGBColorSpace:T.NoColorSpace;
        texture.flipY=flipY;
        texture.userData.translucent=format==='color'&&main.userData.translucent;
        texture.magFilter=texture.minFilter=T.LinearFilter;
        texture.needsUpdate=true;
        (entry.variants??=new Map()).set(key,texture);
        return texture;
    }
    release(entry) {
        entry.value?.dispose();
        if(entry.variants)for(const texture of entry.variants.values())texture.dispose();
        entry.variants=null;entry.mask=null;
        this.bytes-=entry.size;
        entry.value=null;entry.size=0;
    }
    async load(key,entry) {
        entry.pending=true;
        // Coalesce edits during decode; never let an older result win.
        while(this.entries.get(key)===entry) {
            const data=entry.data;
            const value=await decodeImage(data).catch(()=>null);
            if(this.entries.get(key)!==entry){value?.dispose();return;}
            if(data!==entry.data){value?.dispose();continue;}
            const size=value?.image.data.byteLength||0;
            this.release(entry);
            if(this.bytes+size<=32*1024*1024){
                entry.value=value;entry.size=size;this.bytes+=size;
            }else{
                value?.dispose();entry.value=null;entry.size=0;
            }
            entry.pending=false;
            this.onChange();
            return;
        }
    }
    end(){
        for(const [key,entry] of this.entries)if(entry.frame!==this.frame){
            this.release(entry);
            this.entries.delete(key);
        }
    }
    dispose(){this.begin();this.end();}
}
