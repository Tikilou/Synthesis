// Physically based shading of convex 3D solids in an orthographic stage.
// Cook-Torrance GGX, Schlick Fresnel, Smith geometry and clearcoat.
#include "solid.glsl"
const float PI=3.14159265359;
vec3 linearRGB(vec3 c){return pow(clamp(c,0.,1.),vec3(2.2));}
float roundedBox(vec2 p,vec2 halfSize,float radius){
    vec2 q=abs(p)-halfSize+radius;
    return length(max(q,0.))+min(max(q.x,q.y),0.)-radius;
}
float sdfCoverage(float d){return 1.-smoothstep(-.6,.6,d);}
vec3 palette(vec3 c,uint style){
    if(style==1u)return mix(c,vec3(.64,.83,1.),.18);
    if(style==2u)return mix(c,vec3(1.,.24,.035),.40);
    if(style==3u)return mix(c,vec3(.05,.82,.78),.19);
    return c;
}
// Normal of a circular bevel joining a flat face to a vertical side.
// Determine the closest edge of the rounded box in physical pixels;
// short notes use exactly the same construction as long notes.
vec3 bevelNormal(vec2 local,vec2 size,float radius,float dist,float bevel){
    vec2 p=(local-.5)*size;
    vec2 q=abs(p)-size*.5+radius;
    vec2 n=max(q,vec2(0.));
    if(dot(n,n)<.00001)n=q.x>q.y?vec2(1,0):vec2(0,1);
    else n=normalize(n);
    n*=sign(p);
    float slope=clamp(1.+dist/max(bevel,.25),0.,.995);
    return normalize(vec3(n*slope,sqrt(max(.01,1.-slope*slope))));
}
float distribution(float nh,float rough){
    float a2=rough*rough*rough*rough;
    float denom=nh*nh*(a2-1.)+1.;
    return a2/(PI*denom*denom+.00001);
}
vec3 fresnel(vec3 f0,float vh){
    float t=1.-vh,t2=t*t;
    return f0+(1.-f0)*t2*t2*t;
}
vec3 brdf(vec3 albedo,vec3 normal,float rough,float metal,float coat){
    vec3 l=vec3(-.358,-.465,.810),v=vec3(0,0,1);
    vec3 h=normalize(l+v);
    float nl=max(dot(normal,l),0.),nv=max(normal.z,.001);
    float nh=max(dot(normal,h),0.),vh=max(h.z,0.);
    vec3 f0=mix(vec3(.04),albedo,metal);
    vec3 f=fresnel(f0,vh);
    float k=(rough+1.)*(rough+1.)*.125;
    float g=(nl/(nl*(1.-k)+k))*(nv/(nv*(1.-k)+k));
    vec3 diffuse=(1.-f)*(1.-metal)*albedo/PI;
    vec3 spec=f*distribution(nh,rough)*g/(4.*nl*nv+.0001);
    float clearcoat=coat*.04*distribution(nh,.17)*g/(4.*nl*nv+.0001);
    // Studio environment: two broad softboxes and an overhead strip.
    // Reflection is direction-dependent and roughness-filtered, not a
    // fixed highlight texture. No screen-space ray tracing is claimed.
    vec3 r=reflect(-v,normal);
    float soft=1.-smoothstep(.08+rough*.3,.48+rough*.3,abs(r.x+.35));
    float rim=1.-smoothstep(.06,.24+rough*.30,abs(r.x-.68));
    vec3 environment=vec3(.08,.095,.12)+vec3(.74,.80,.88)*soft*.38+vec3(.9,.83,.72)*rim*.16;
    return albedo*.12+(diffuse+spec+vec3(clearcoat))*nl*2.5+
        environment*fresnel(f0,nv)*(1.-rough*.70)+albedo*.08*max(normal.x,0.);
}
vec3 barMaterial(vec2 local,vec2 size,float dist,float unit,vec3 note,uint style,float time,float seed,
    float intensity,float gloss,vec4 params,vec3 nearby,vec3 backdrop){
    float radius=min(3.6*unit,min(size.x,size.y)*.38);
    float bevel=max(.7,min(size.x*.18,4.2*unit));
    SolidHit hit=solidIntersection(local,size,min(size.x*.70,11.*unit),bevel,.20);
    vec3 n=hit.hit?hit.normal:bevelNormal(local,size,radius,dist,bevel);
    vec3 base=linearRGB(note);
    float rough=clamp(params.x*(style==1u||style==5u?.50:style==6u?.65:style==3u?.72:1.),.055,1.);
    float metal=style==6u?max(.82,params.y):style==1u?max(.28,params.y):style==5u?.01:params.y;
    float coat=params.z;
    float emit=params.w;
    float x=clamp(local.x,0.,1.),y=clamp(local.y,0.,1.);
    float rim=exp(-abs(dist+.85*unit)/max(.45,.55*unit));
    float center=1.-abs(x*2.-1.);
    float longitudinal=.86+.14*sin(y*PI);
    vec3 lit=brdf(base,n,rough,metal,coat)*longitudinal;
    float facet=1.;
    if(style==1u){
        // Narrow faceted crown and cool prismatic inner seam.
        // Directional internal facets, dark body and sharp split-spectrum
        // crown reflections. Screen-space widths remain subpixel filtered.
        float facetCoord=abs(x-.5)*2.+abs(fract(y*3.5+x*.5)-.5)*.35;
        facet=.42+.58*smoothstep(.15,.72,facetCoord);
        lit*=facet;
        float seam=exp(-pow((x-.25)*13.,2.));
        float split=exp(-pow((x-.72)*19.,2.));
        lit+=mix(base,vec3(.55,.78,1.),.46)*seam*.85+vec3(.22,.09,.38)*split*.28;
    }
    if(style==2u){
        float path=y*25.-time*4.+seed+sin(x*11.+time*1.8)*1.9;
        float furnace=sin(path)*.5+.5;
        float seam=pow(max(0.,sin(x*17.+sin(path*.55)*2.)),12.);
        vec3 molten=mix(base*.28,vec3(1.,.19,.025),pow(furnace,2.));
        lit=lit*.55+molten*(.35+.62*seam);
    }
    if(style==3u){
        float wave=sin(y*25.+sin(x*8.+time*2.)*2.1-time*3.);
        float meniscus=exp(-pow((y-.055-.025*sin(x*PI))*23.,2.));
        float caustic=pow(max(0.,wave),12.);
        lit=lit*.65+base*(.08+.32*caustic)+mix(base,vec3(.76,.95,1.),.5)*meniscus*.65;
        lit+=backdrop*.21*exp(-hit.thickness/max(size.x,.1));
    }
    if(style==5u){
        // Beer-Lambert absorption over the actual entry/exit distance.
        // Transmitted background is sampled before the solid is composited.
        float path=hit.thickness/max(size.x,.1);
        vec3 transmission=exp(-(vec3(.25)+1.-base)*path*2.2);
        float reflectance=fresnel(vec3(.04),max(n.z,0.)).x;
        lit=lit*.38+backdrop*transmission*(1.-reflectance)+base*transmission*.13;
        rim*=1.65;
        emit*=.38;
    }
    if(style==6u){
        // Brushed polished metal, subtle longitudinal grain.
        float brushed=.83+.17*sin(x*175.+seed);
        float strip=exp(-pow((x-.38)*9.,2.));
        lit=lit*brushed+mix(base,vec3(.70,.78,.86),.6)*strip*.52;
        emit*=.24;
    }
    if(style==4u)return base*.85+base*rim*.1;
    vec3 core=base*(.12+.66*center)*emit*intensity;
    vec3 edge=mix(base,vec3(1.),style==5u?.58:.33)*rim*(.45+.6*coat)*gloss*intensity;
    // Animated inner flow and running contour in physical pixels: a long
    // note has the same spatial wavelength as a short one. No spill outside
    // the rounded signed-distance mask. Time is independent of playback.
    float along=y*size.y/max(unit,.001);
    float flowPhase=along*.105-time*(style==2u?5.8:style==3u?3.8:2.8)+seed*.173;
    float wave=.5+.5*sin(flowPhase+sin(x*8.+time*.8)*.7);
    float thread=pow(max(0.,sin(x*15.+flowPhase*.44)),10.);
    float pulse=pow(.5+.5*sin(flowPhase*.68+x*2.7),7.);
    vec3 gleam=mix(base,vec3(.85,.94,1.),style==1u||style==5u?.45:.22);
    float inside=smoothstep(.03,.20,x)*(1.-smoothstep(.80,.97,x));
    vec3 inner=gleam*inside*(.025+.12*wave+.16*thread*pulse)*intensity;
    vec3 movingRim=gleam*rim*(.065+.36*pulse)*gloss*intensity;
    return lit+core+edge+inner+movingRim+nearby*base*.10*coat;
}
vec3 keyMaterial(vec2 local,vec2 size,float dist,float unit,bool black,vec3 note,float strength,
    float intensity,float gloss,float roughness,float coat){
    float y=clamp(local.y,0.,1.),x=clamp(local.x,0.,1.);
    float radius=min(2.*unit,min(size.x,size.y)*.4);
    float bevel=max(.7,min(size.x*.18,(black?4.2:2.6)*unit));
    // Elevated ebony and ivory keys have distinct physical depths. A
    // depressed key changes its angle while the projected hit box stays fixed.
    float depth=min(size.x*(black?.94:.67),(black?18.:14.)*unit);
    SolidHit hit=solidIntersection(local,size,depth,bevel,.42-strength*.10);
    vec3 normal=hit.hit?hit.normal:bevelNormal(local,size,radius,dist,bevel);
    vec3 ivory=mix(vec3(.57,.59,.63),vec3(.89,.90,.89),smoothstep(0.,.62,y));
    vec3 ebony=mix(vec3(.010,.013,.019),vec3(.029,.037,.050),y);
    vec3 base=black?ebony:ivory;
    vec3 lit=brdf(base,normal,clamp(roughness*(black?.73:1.12),.055,1.),black?.16:.0,coat);
    // Ivory caps and ebony blocks have a lacquered crown, a darker
    // skirt, and subtle occlusion at their lower edge. Highlights are
    // driven by the actual mesh normals and studio environment.
    float topShade=1.-.30*exp(-y*12.);
    float grain=black?1.+.045*sin(x*91.+sin(y*25.)*2.):1.+.012*sin(x*112.+y*11.);
    lit*=grain;
    // The front bevel catches a thin reflection while its underside is
    // dark: this gives the key a visible physical thickness.
    float front=hit.hit?max(0.,normal.y)*smoothstep(.60,1.,y):0.;
    lit=lit*topShade+base*(black?.10:.29)+vec3(front*.065*gloss);
    lit*=1.-front*.46;
    lit+=vec3(.065,.067,.070)*pow(max(0.,normal.z),8.)*gloss*coat*(black?.55:.20);
    float edge=1.-smoothstep(0.,bevel,max(-dist,0.));
    lit*=1.-.22*edge;
    vec3 illumination=linearRGB(note)*(1.05+intensity*.54);
    return mix(lit,lit*.20+illumination*(.5+.5*y),strength*.82);
}
