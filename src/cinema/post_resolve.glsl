// HDR resolve: bilinear bloom upsample, filmic tone mapping, sRGB transfer.
// Output is opaque Cairo-compatible BGRA8; no OpenGL is involved.
layout(local_size_x=8,local_size_y=8) in;
layout(std430,binding=0) readonly buffer SceneData {uint data[];};
#ifdef OSYN_DMA
layout(rgba8,binding=5) uniform writeonly image2D targetImage;
#else
layout(std430,binding=1) writeonly buffer PixelData {uint pixels[];};
#endif
layout(std430,binding=2) readonly buffer LightData {uvec2 light[];};
vec3 loadLight(uint i){return vec3(unpackHalf2x16(light[i].x),unpackHalf2x16(light[i].y).x);}
vec3 bloomAt(vec2 uv,uvec2 extent,uint base){
    vec2 f=uv*vec2(extent)-.5;
    ivec2 i=ivec2(floor(f));vec2 t=fract(f);
    ivec2 m=ivec2(extent)-1;
    uvec2 a=uvec2(clamp(i,ivec2(0),m)),b=uvec2(clamp(i+ivec2(1,0),ivec2(0),m));
    uvec2 c=uvec2(clamp(i+ivec2(0,1),ivec2(0),m)),d=uvec2(clamp(i+ivec2(1),ivec2(0),m));
    return mix(mix(loadLight(base+a.y*extent.x+a.x),loadLight(base+b.y*extent.x+b.x),t.x),
               mix(loadLight(base+c.y*extent.x+c.x),loadLight(base+d.y*extent.x+d.x),t.x),t.y);
}
vec3 filmic(vec3 c){return clamp((c*(2.51*c+.03))/(c*(2.43*c+.59)+.14),0.,1.);}
void main(){
    uvec2 p=gl_GlobalInvocationID.xy,full=uvec2(data[0],data[1]);
    if(any(greaterThanEqual(p,full)))return;
    uint index=p.y*full.x+p.x;
    vec3 hdr=loadLight(index);
    vec3 bloom=bloomAt((vec2(p)+.5)/vec2(full),(full+3u)/4u,full.x*full.y);
    float gain=data[6]==4u?0.:.50*float(data[16])*.01;
    vec3 c=filmic((hdr+bloom*gain)*float(data[17])*.01);
    c=mix(12.92*c,1.055*pow(c,vec3(1./2.4))-.055,step(vec3(.0031308),c));
#ifdef OSYN_DMA
    imageStore(targetImage,ivec2(p),vec4(clamp(c,0.,1.),1.));
#else
    pixels[index]=packUnorm4x8(vec4(clamp(c.bgr,0.,1.),1.));
#endif
}
