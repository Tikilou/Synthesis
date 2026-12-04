#!/usr/bin/env bash
# SPDX-License-Identifier: AGPL-3.0-only
set -euo pipefail
cd "$(dirname "$0")/../src/cinema"
for shader in *.comp; do
    glslangValidator -V --target-env vulkan1.1 -I. "$shader" -o "${shader%.comp}.spv"
    spirv-val --target-env vulkan1.1 "${shader%.comp}.spv"
done
