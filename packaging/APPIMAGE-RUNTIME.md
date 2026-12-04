# AppImage runtime

The AppImage prefix is the unmodified upstream x86-64 type-2 runtime from
AppImage/type2-runtime release 20251108, source revision dd6cebe.
The runtime is distributed separately from the Synthesis application under
its upstream terms. See APPIMAGE-RUNTIME-LICENSE.

Binary:
https://github.com/AppImage/type2-runtime/releases/download/20251108/runtime-x86_64

SHA-256:
2fca8b443c92510f1483a883f60061ad09b46b978b2631c807cd873a47ec260d

Corresponding upstream source and build instructions:
https://github.com/AppImage/type2-runtime/tree/dd6cebe
https://github.com/AppImage/type2-runtime/blob/dd6cebe/BUILD.md

The upstream build scripts specify the dependencies of the static runtime.
The runtime is replaceable independently of the Synthesis payload by
rebuilding with a compatible type-2 runtime. The appimagetool build tool
itself is not distributed in the release.
