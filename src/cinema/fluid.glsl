// Persistent three-dimensional fluid volume. Six vec4 voxel planes:
// velocity, premultiplied dye/density, advected velocity, advected dye,
// pressure A/B. A final 2D plane stores column-integrated density for
// conservative empty-space rejection and refraction during ray integration.
const uvec3 FLUID_SIZE=uvec3(128,72,16);
const uint CELLS=128u*72u*16u;
const uint COLUMN_BASE=6u*CELLS;
uint cell(ivec3 p){
    uvec3 q=uvec3(clamp(p,ivec3(0),ivec3(FLUID_SIZE)-1));
    return (q.z*FLUID_SIZE.y+q.y)*FLUID_SIZE.x+q.x;
}
uint column(ivec2 p){
    uvec2 q=uvec2(clamp(p,ivec2(0),ivec2(FLUID_SIZE.xy)-1));
    return q.y*FLUID_SIZE.x+q.x;
}
