// Analytic trajectories are evaluated on the GPU, not random static pixels.
// Each emitter has deterministic launch velocity, drag, gravity, wind and
// lifetime. A trail integrates the preceding part of its trajectory.
// This is a ballistic particle model, not a persistent fluid simulation.
float hash(float s){return fract(sin(s*127.1+31.7)*43758.5453);}
float noise2(vec2 p){
    vec2 i=floor(p), f=fract(p);f=f*f*(3.-2.*f);
    float a=hash(dot(i,vec2(17.17,131.7))),b=hash(dot(i+vec2(1,0),vec2(17.17,131.7)));
    float c=hash(dot(i+vec2(0,1),vec2(17.17,131.7))),d=hash(dot(i+vec2(1),vec2(17.17,131.7)));
    return mix(mix(a,b,f.x),mix(c,d,f.x),f.y);
}
float fbm(vec2 p){return noise2(p)*.60+noise2(p*2.07+11.)*.28+noise2(p*4.11-7.)*.12;}
float segmentDistance(vec2 p,vec2 a,vec2 b){
    vec2 d=b-a;return length(p-a-d*clamp(dot(p-a,d)/max(dot(d,d),.0001),0.,1.));
}
vec2 trajectory(float t,vec2 velocity,float seed,uint style){
    float drag=(1.-exp(-2.1*t))/2.1;
    float turbulence=sin(t*7.+seed)*t*t*(style==3u?48.:16.);
    return velocity*drag+vec2(turbulence,38.*t*t);
}
vec3 impactLight(vec2 p,vec2 center,vec2 size,float unit,vec3 note,
    float strength,float age,float seed,uint style,float intensity,float atmosphere){
    if(strength<=0.)return vec3(0);
    // All impacts originate exactly at the visible key strike line.
    vec2 origin=vec2(center.x,center.y+size.y*.25);
    vec2 q=(p-origin)/max(unit,.001);
    float t=clamp(age,0.,1.)*1.1;
    float decay=exp(-t*5.);
    vec3 energy=linearRGB(note)*strength*intensity;
    float core=exp(-dot(q/vec2(13.,6.),q/vec2(13.,6.)))*(.42+2.8*decay);
    float halo=exp(-dot(q/vec2(37.,19.),q/vec2(37.,19.)))*.30;
    if(style==4u)return energy*core*.32;
    // A coherent contact wave radiates along the strike plane, not the
    // complete scene. Styles have different optical profiles and decay.
    float radial=length(q*vec2(1.,2.6));
    float ring=exp(-pow((radial-(5.+t*68.))/2.3,2.))*decay*.65;
    float rise=max(0.,-q.y);
    float envelope=exp(-rise/25.)*smoothstep(1.,9.,rise)*exp(-pow(q.x/(8.+rise*.10),2.));
    float density=fbm(vec2(q.x*.075,q.y*.057+t*2.4)+seed);
    vec3 color=energy*(core*.82+halo+ring);
    if(style==1u||style==5u){
        // Caustic lobes from a dispersive, faceted impact. Multiple
        // coherent arc fragments, separated chromatic scattering.
        float a=atan(q.y*2.6,q.x+.0001);
        float facets=.30+.70*pow(abs(cos(a*6.+seed)),4.);
        float wave=5.+t*77.;
        float prism=exp(-pow((radial-wave)/1.6,2.))*facets*decay;
        float caustic=exp(-pow((radial-wave*.71)/2.1,2.))*pow(abs(cos(a*3.-seed)),3.)*decay;
        color+=mix(energy,vec3(.6,.85,1.)*strength*intensity,.35)*prism*1.35;
        color+=energy*caustic*.66;
    }else if(style==3u){
        // Three outward capillary waves with phase variation rather
        // than a single uniform ring. The fluid field supplies the wake.
        float wave=radial-(5.+t*78.);
        float ripple=exp(-pow(wave/14.,2.))*(.5+.5*cos(wave*.65+t*3.));
        color+=energy*ripple*decay*.75;
    }else if(style==2u){
        // Rising, tapering hot core below a cooler billowing plume.
        float tongue=sin(rise*.087+t*7.+seed)*(2.+rise*.07);
        float flame=exp(-pow((q.x-tongue)/(5.+rise*.10),2.))*exp(-rise/22.)*smoothstep(0.,8.,rise);
        float tongue2=sin(rise*.062-t*6.+seed+2.)*(5.+rise*.18);
        float edge=exp(-pow((q.x-tongue2)/(2.+rise*.045),2.))*exp(-rise/28.)*smoothstep(0.,14.,rise);
        color+=mix(energy,vec3(1.,.36,.045)*strength*intensity,.62)*flame*(.12+.40*density)*(.15+.45*decay);
        color+=vec3(1.,.14,.008)*strength*intensity*edge*density*.22;
    }else if(style==6u){
        // Thin incandescent arcs with a warm falloff on polished metal.
        float arc=exp(-pow((radial-6.-t*55.)/1.1,2.))*decay;
        color+=mix(energy,vec3(1.,.45,.12)*strength*intensity,.4)*arc*.9;
    }
    color+=energy*envelope*density*density*(.035+.16*decay)*min(atmosphere,1.);
    float flare=exp(-abs(q.x)/26.-abs(q.y)/1.1)*decay;
    color+=mix(energy,vec3(strength*intensity),.25)*flare*1.35;
    // Compact smooth support before the tile/impact rectangle ends.
    vec2 local=(p-(center-size*.5))/max(size,vec2(.001));
    vec2 fade=smoothstep(vec2(0.),vec2(.18),local)*(1.-smoothstep(vec2(.82),vec2(1.),local));
    return color*fade.x*fade.y;
}
