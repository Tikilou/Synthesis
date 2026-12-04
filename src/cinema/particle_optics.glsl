// Style-specific native-resolution particle optics. The simulation owns
// trajectories and lifetimes; this file only converts them to radiance.
uint particleFamily(uint index,uint style){
    uint lane=index%4u;
    if(style==1u||style==5u)return lane<2u?2u:lane==2u?1u:0u; // shards/filaments
    if(style==2u||style==6u)return lane<2u?1u:lane==2u?0u:3u; // hot streaks/embers
    if(style==3u)return lane<2u?3u:lane==2u?1u:0u; // droplets/ribbons
    return lane==0u?0u:lane==1u?1u:lane==2u?1u:2u;
}
vec2 particleAxes(vec2 q,vec4 ends){
    vec2 direction=ends.xy-ends.zw;
    float len=length(direction);
    vec2 axis=len>.001?direction/len:vec2(0.,-1.);
    vec2 d=q-ends.xy;
    return vec2(dot(d,axis),dot(d,vec2(-axis.y,axis.x)));
}
vec4 particleRadiance(vec2 q,vec4 ends,vec4 attr,uint index,uint style,vec3 energy,float intensity){
    float radius=max(attr.x,.25),opacity=attr.y;
    float d=segmentDistance(q,ends.xy,ends.zw);
    vec2 axes=particleAxes(q,ends);
    uint family=particleFamily(index,style);
    float core=0.,fringe=0.;
    vec3 pigment=energy;
    if(family==0u){
        // Small, almost diffraction-limited spark with a soft fringe.
        float a=length(q-ends.xy);
        core=exp(-a*a/(radius*radius))*.95;
        fringe=exp(-a/(radius*2.3))*.18;
    }else if(family==1u){
        // Tapered luminous ribbon: narrow, white-hot centre and a
        // coloured envelope, curving with the integrated trajectory.
        float fraction=clamp(1.+axes.x/max(length(ends.xy-ends.zw),.2),0.,1.);
        float width=radius*(.38+.68*fraction);
        core=exp(-d*d/(width*width))*(.25+.75*fraction)*2.15;
        fringe=exp(-d/(radius*2.0))*.22;
        if(style==2u||style==6u)pigment=mix(energy,vec3(1.,.17,.025)*intensity,.32);
    }else if(family==2u){
        // Faceted crystal with two bright edges and a darker interior.
        float diamond=abs(axes.x)/(radius*2.2)+abs(axes.y)/radius;
        float coverage=1.-smoothstep(.75,1.1,diamond);
        float facet=axes.y>0.?.35:.95;
        core=coverage*facet+exp(-pow((diamond-.83)*5.,2.))*.45;
        fringe=exp(-length(axes)/(radius*2.4))*.10;
        if(style==1u||style==5u)pigment=mix(energy,vec3(.55,.78,1.)*intensity,.28);
    }else{
        // Droplet or ember with a denser head and a longer, soft wake.
        float ellipse=length(axes/vec2(radius*2.1,radius*.85));
        core=exp(-ellipse*ellipse)*.85+exp(-d*d/(radius*radius*1.3))*.24;
        fringe=exp(-d/(radius*2.6))*.20;
        if(style==3u){
            // Tiny displaced specular lobe makes the droplet read as a
            // glossy liquid surface, rather than another point light.
            core+=exp(-dot(axes-vec2(.45,-.45)*radius,axes-vec2(.45,-.45)*radius)/(radius*radius*.16))*.65;
        }
    }
    float white=family==1u?.48:family==2u?.36:.22;
    vec3 c=(mix(pigment,vec3(intensity),white)*core+pigment*fringe)*opacity;
    return vec4(c,clamp((core+fringe)*opacity,0.,1.));
}
