// Persistent slots are indexed by MIDI pitch, not transient scene order.
// Three cohorts preserve trails during fast same-pitch reattacks.
const uint PER_BURST=24u;
const uint COHORTS=3u;
const uint PER_PITCH=PER_BURST*COHORTS;
const uint PARTICLE_COUNT=128u*PER_PITCH;
const uint STRIDE=4u;
uint pitchSlot(float seed){return uint(clamp(round(seed),0.,127.));}
