// The arithmetic of one correction layer, shared by the two shaders that apply layers (gpu.wgsl: one layer on an image
// the processor handed over; resident.wgsl: all layers in one pass on the image that stays on the card). The including
// shader defines `pp(k)` (parameter k of the layer being applied, see `layer_params` in correction.rs) and the arrays
// `fine`, `medium`, `wide` (the spatial planes) and `gt` (grading table, from the float `pp(1063)` on).
// The channels are written out: a vector component picked by a loop variable as the target of an assignment makes the
// shader compiler of Direct3D (FXC) unroll that loop and all loops around it, and it gives up on the loop over layers.
fn smooth1(v:f32)->f32 {let t=clamp(v,0.0,1.0);return t*t*(3.0-2.0*t);}
fn lum(v:vec3<f32>)->f32{return dot(v,vec3(0.2126,0.7152,0.0722));}
fn limit1(v:f32,t:f32)->f32{return v/(1.0+(v/t)*(v/t));}
fn enc(v:f32)->f32{let a=abs(v);var e:f32;if a<=0.0031308{e=a*12.92;}else{e=1.055*pow(a,1.0/2.4)-0.055;}return select(e,-e,v<0.0);}
fn dec(e:f32)->f32{let a=abs(e);var v:f32;if a<=0.04045{v=a/12.92;}else{v=pow((a+0.055)/1.055,2.4);}return select(v,-v,e<0.0);}
fn sstep(a:f32,b:f32,x:f32)->f32{return smooth1((x-a)/(b-a));}
// grading table (grade_table.rs, GradeTable::sample): trilinear over the encoded cube, values outside 0…1 keep their distance
fn gt_at(i:vec3<u32>,n:u32)->vec3<f32>{let k=bitcast<u32>(pp(1063u))+((i.x*n+i.y)*n+i.z)*3u;return vec3(gt[k],gt[k+1u],gt[k+2u]);}
fn graded(e:vec3<f32>)->vec3<f32>{
 let n=u32(pp(1060u));let ec=clamp(e,vec3(0.0),vec3(1.0));let f=ec*f32(n-1u);let i=min(vec3<u32>(f),vec3(n-2u));let t=f-vec3<f32>(i);
 var o=vec3(0.0);
 for(var d=0u;d<8u;d++){let b=vec3((d>>2u)&1u,(d>>1u)&1u,d&1u);let w=select(1.0-t.x,t.x,b.x==1u)*select(1.0-t.y,t.y,b.y==1u)*select(1.0-t.z,t.z,b.z==1u);o+=w*gt_at(i+b,n);}
 return o+(e-ec);
}
// blacks slider p[17] (lib.rs blacks_ev), MID_GRAY 0.1845, BLACKS_OFFSET 0.12
fn blacks_ev(y:f32)->f32{let x=log2(max(y,1e-9)/0.1845);let r=0.12*abs(pp(17u))*exp2(-max(x,-40.0))*(1.0-smooth1((x+2.0)/3.0));
 if pp(17u)<0.0{return -log2(1.0+r);} return log2(0.5*(1.0+sqrt(1.0+4.0*r)));}
// lib.rs blacks_scale: lifted blacks amplify the colour of a pixel with a negative channel only like a pixel as bright
// as its noise; the luminance keeps the curve
fn blacks_scale(v:vec3<f32>)->vec3<f32>{let y=lum(v);let neg=max(-min(v.x,min(v.y,v.z)),0.0);let k=blacks_ev(y);
 if pp(17u)<=0.0||neg==0.0{if k==0.0{return v;} return v*exp2(k);}
 let gc=exp2(blacks_ev(max(y,0.0)+neg));if y<=0.0{return v*gc;} return v*gc+vec3((exp2(k)-gc)*y);}
// p[1059] grading table on, p[1060] its points per axis
// params of version 4: p[16] whites, flag p[15]: p[17] blacks, p[18] dehaze, p[19..28] grading offsets, p[28] grading on,
// p[29] pivot, p[30] curve on, p[31..31+1024] curve table, p[1055..1059] borders of the grading weights
fn curve1(v0:f32)->f32{let e=enc(v0);let f=clamp(e,0.0,1.0)*1023.0;let i=min(u32(f),1022u);let t=f-f32(i);let v=pp(31u+i)+(pp(32u+i)-pp(31u+i))*t;return dec(v+max(e-1.0,0.0));}
fn offset1(v:f32,ws:f32,wm:f32,wh:f32,c:u32)->f32{return dec(enc(v)+ws*pp(19u+c)+wm*pp(22u+c)+wh*pp(25u+c));}
fn extra(q0:vec3<f32>,y:f32)->vec3<f32>{
 var q=q0;
 // blacks: the global curve, noise-robust (lib.rs blacks_scale with ev 0)
 if pp(17u)!=0.0{q=blacks_scale(q);}
 if pp(18u)>0.0{let h=pp(18u)*0.15;q=(q-vec3(h*0.35))/(1.0-h);}else if pp(18u)<0.0{let h=-pp(18u)*0.15;q=q*(1.0-h)+vec3(h*0.35);}
 if pp(30u)!=0.0{q=vec3(curve1(q.x),curve1(q.y),curve1(q.z));}
 if pp(28u)!=0.0{let l=clamp(enc(max(lum(q),0.0)),0.0,1.0);let ws=1.0-sstep(pp(1055u),pp(1056u),l);let wh=sstep(pp(1057u),pp(1058u),l);let wm=max(1.0-ws-wh,0.0);
  q=vec3(offset1(q.x,ws,wm,wh,0u),offset1(q.y,ws,wm,wh,1u),offset1(q.z,ws,wm,wh,2u));}
 if pp(1059u)!=0.0{let g=graded(vec3(enc(q.x),enc(q.y),enc(q.z)));q=vec3(dec(g.x),dec(g.y),dec(g.z));}
 return q;
}
// One channel of a layer before its curve and colour: detail from the planes at float index `i`, gain `k`, contrast.
fn tone1(v:f32,k:f32,i:u32)->f32{
 var f=v;
 if pp(14u)!=0.0||pp(13u)!=0.0{let delta=fine[i]-v;f+=pp(14u)*limit1(delta,0.03)+pp(13u)*limit1(-delta,0.025);}
 if pp(12u)!=0.0{f+=0.5*pp(12u)*limit1(v-medium[i],0.04);}
 if pp(11u)!=0.0{f+=0.5*pp(11u)*limit1(v-wide[i],0.08);}
 f*=k;if pp(5u)!=0.0{f=0.18*pow(abs(f/0.18),1.0+0.5*pp(5u))*sign(f);}
 return f;
}
// The value a layer makes of pixel `v` (planes read at float index `j`), before the weight: `v + a * (q - v)` is the result.
// Planes not needed (their sliders are 0) are not read: they may hold anything.
fn layer_pixel(v:vec3<f32>,j:u32)->vec3<f32>{
 let y=max(lum(v),0.0);var ev=pp(4u)+pp(7u)*(1.0-smooth1(y/0.5))+pp(6u)*smooth1((y-0.25)/0.75);if pp(16u)!=0.0{ev+=pp(16u)*smooth1(y-0.5);}
 let gains=exp2(vec3(0.5*pp(8u)-0.25*pp(9u),0.5*pp(9u),-0.5*pp(8u)-0.25*pp(9u)));
 let k=exp2(ev)*gains;
 var q=vec3(tone1(v.x,k.x,j),tone1(v.y,k.y,j+1u),tone1(v.z,k.z,j+2u));
 if pp(15u)!=0.0{q=extra(q,y);}
 let sat=pp(10u)+0.3*pp(18u);let yq=lum(q);if sat!=0.0{q=vec3(yq)+(q-vec3(yq))*(1.0+sat);}
 return q;
}
