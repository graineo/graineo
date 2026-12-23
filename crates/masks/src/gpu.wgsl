@group(0) @binding(0) var<storage,read> p:array<f32>;
@group(0) @binding(1) var<storage,read> src:array<f32>;
@group(0) @binding(2) var<storage,read> mask:array<f32>;
@group(0) @binding(3) var<storage,read> fine:array<f32>;
@group(0) @binding(4) var<storage,read> medium:array<f32>;
@group(0) @binding(5) var<storage,read> wide:array<f32>;
@group(0) @binding(6) var<storage,read_write> dst:array<f32>;
@group(0) @binding(7) var<storage,read> gt:array<f32>;
fn pp(k:u32)->f32{return p[k];}
#SHARED#
@compute @workgroup_size(64) fn box_h(@builtin(global_invocation_id) id:vec3<u32>){
 let w=u32(p[0]);let h=u32(p[1]);if id.x>=h*3u{return;} let y=id.x/3u;let c=id.x%3u;let r=clamp(i32(p[2]),0,1048576);var sum=0.0;
 for(var d = -r;d<=r;d++){let x=u32(clamp(d,0,i32(w)-1));sum+=src[(y*w+x)*3u+c];}
 for(var x=0u;x<w;x++){dst[(y*w+x)*3u+c]=sum/f32(2*r+1);let add=min(x+u32(r)+1u,w-1u);let sub=u32(max(i32(x)-r,0));sum+=src[(y*w+add)*3u+c]-src[(y*w+sub)*3u+c];}
}
@compute @workgroup_size(64) fn box_v(@builtin(global_invocation_id) id:vec3<u32>){
 let w=u32(p[0]);let h=u32(p[1]);if id.x>=w*3u{return;} let x=id.x/3u;let c=id.x%3u;let r=clamp(i32(p[2]),0,1048576);var sum=0.0;
 for(var d = -r;d<=r;d++){let y=u32(clamp(d,0,i32(h)-1));sum+=src[(y*w+x)*3u+c];}
 for(var y=0u;y<h;y++){dst[(y*w+x)*3u+c]=sum/f32(2*r+1);let add=min(y+u32(r)+1u,h-1u);let sub=u32(max(i32(y)-r,0));sum+=src[(add*w+x)*3u+c]-src[(sub*w+x)*3u+c];}
}
@compute @workgroup_size(16,16) fn correct(@builtin(global_invocation_id) id:vec3<u32>){
 let w=u32(p[0]);let h=u32(p[1]);if id.x>=w||id.y>=h{return;}
 let i=id.y*w+id.x;let j=i*3u;let a=mask[i];let v=vec3(src[j],src[j+1u],src[j+2u]);
 if a==0.0{dst[j]=v.x;dst[j+1u]=v.y;dst[j+2u]=v.z;return;}
 let q=layer_pixel(v,j);
 let out=v+a*(q-v);dst[j]=out.x;dst[j+1u]=out.y;dst[j+2u]=out.z;
}
