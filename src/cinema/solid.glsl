// Parametric indexed mesh: four eight-vertex rings, 48 side triangles
// and two six-triangle caps. Orthographic ray/mesh intersection, with
// an exact cap fast path. The silhouette is constrained to the MIDI
// rectangle so changing the camera cannot move a note's hit target.
struct SolidHit {vec3 normal;float depth;float thickness;bool hit;};
struct MeshRay {vec2 point;vec3 view;vec3 down;float nearest;float farthest;vec3 normal;bool hit;};
vec2 octVertex(int i,vec2 halfSize,float corner){
    if(i==0)return vec2(-halfSize.x+corner,-halfSize.y);
    if(i==1)return vec2(halfSize.x-corner,-halfSize.y);
    if(i==2)return vec2(halfSize.x,-halfSize.y+corner);
    if(i==3)return vec2(halfSize.x,halfSize.y-corner);
    if(i==4)return vec2(halfSize.x-corner,halfSize.y);
    if(i==5)return vec2(-halfSize.x+corner,halfSize.y);
    if(i==6)return vec2(-halfSize.x,halfSize.y-corner);
    return vec2(-halfSize.x,-halfSize.y+corner);
}
bool inOctagon(vec2 p,vec2 h,float corner){
    p=abs(p);
    return all(lessThanEqual(p,h))&&p.x+p.y<=h.x+h.y-corner;
}
vec2 projectMesh(vec3 p,vec3 down){return vec2(p.x,dot(p,down));}
void recordMeshHit(inout MeshRay ray,float depth,vec3 normal){
    if(depth>ray.nearest){ray.nearest=depth;ray.normal=normal;}
    ray.farthest=min(ray.farthest,depth);ray.hit=true;
}
float cross2(vec2 a,vec2 b){return a.x*b.y-a.y*b.x;}
void meshTriangle(inout MeshRay ray,vec3 a,vec3 b,vec3 c){
    vec2 pa=projectMesh(a,ray.down),pb=projectMesh(b,ray.down),pc=projectMesh(c,ray.down);
    vec2 lo=min(pa,min(pb,pc)),hi=max(pa,max(pb,pc));
    if(any(lessThan(ray.point,lo))||any(greaterThan(ray.point,hi)))return;
    vec2 u=pb-pa,v=pc-pa,w=ray.point-pa;
    float det=cross2(u,v);
    if(abs(det)<.00001)return;
    float s=cross2(w,v)/det,t=cross2(u,w)/det;
    if(s<-.00001||t<-.00001||s+t>1.00001)return;
    vec3 hit=a+s*(b-a)+t*(c-a);
    vec3 normal=normalize(cross(b-a,c-a));
    recordMeshHit(ray,dot(hit,ray.view),normal);
}
vec3 ringVertex(int i,int ring,vec2 h,float hz,float bevel,float corner){
    // Lower skirt, lower shoulder, upper shoulder, inset crown.
    float inset=ring==0?bevel*.46:ring==3?bevel:0.;
    float z=ring==0?-hz:ring==1?-hz+bevel*.46:ring==2?hz-bevel:hz;
    vec2 extent=max(h-inset,vec2(.04));
    float c=min(max(.02,corner-inset*.52),min(extent.x,extent.y)*.45);
    return vec3(octVertex(i,extent,c),z);
}
SolidHit solidIntersection(vec2 local,vec2 size,float depth,float bevel,float angle){
    float sn=sin(angle),cs=max(cos(angle),.2);
    vec3 view=vec3(0.,sn,cs),down=vec3(0.,cs,-sn);
    float hz=min(depth*.5,size.y*.23);
    vec2 h=vec2(size.x*.5,max(.1,(size.y*.5-hz*abs(sn))/cs));
    float b=max(.025,min(bevel,min(h.x,min(h.y,hz))*.72));
    float corner=min(max(b*1.65,.04),min(h.x,h.y)*.45);
    vec2 p=(local-.5)*size;
    MeshRay ray=MeshRay(p,view,down,-1e9,1e9,view,false);
    // The caps are triangulated convex octagons. Testing the whole cap
    // via its half-planes is mathematically equivalent to its triangle fan.
    vec3 top=ringVertex(0,3,h,hz,b,corner),bottom=ringVertex(0,0,h,hz,b,corner);
    vec2 ht=max(h-b,vec2(.04)),hb=max(h-b*.46,vec2(.04));
    float ct=min(max(.02,corner-b*.52),min(ht.x,ht.y)*.45);
    float cb=min(max(.02,corner-b*.46*.52),min(hb.x,hb.y)*.45);
    vec2 tp=vec2(p.x,(p.y+top.z*sn)/cs);
    vec2 bp=vec2(p.x,(p.y+bottom.z*sn)/cs);
    bool topHit=inOctagon(tp,ht,ct),bottomHit=inOctagon(bp,hb,cb);
    if(topHit)recordMeshHit(ray,dot(vec3(tp,top.z),view),vec3(0.,0.,1.));
    if(bottomHit)recordMeshHit(ray,dot(vec3(bp,bottom.z),view),vec3(0.,0.,-1.));
    // For a convex solid with both cap intersections there is no closer
    // or farther side intersection. Only edge pixels visit side triangles.
    if(!(topHit&&bottomHit)){
        for(int r=0;r<3;r++)for(int i=0;i<8;i++){
            int j=(i+1)%8;
            vec3 a=ringVertex(i,r,h,hz,b,corner);
            vec3 d=ringVertex(j,r,h,hz,b,corner);
            vec3 c=ringVertex(j,r+1,h,hz,b,corner);
            vec3 e=ringVertex(i,r+1,h,hz,b,corner);
            // Outward winding; every side quad is two indexed triangles.
            if(p.x<min(min(a.x,d.x),min(c.x,e.x))||p.x>max(max(a.x,d.x),max(c.x,e.x)))continue;
            meshTriangle(ray,a,d,c);
            meshTriangle(ray,a,c,e);
        }
    }
    vec3 n=vec3(ray.normal.x,dot(ray.normal,down),dot(ray.normal,view));
    return SolidHit(n,ray.nearest,ray.hit?max(0.,ray.nearest-ray.farthest):0.,ray.hit);
}
