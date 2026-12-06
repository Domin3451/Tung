#!/usr/bin/env bash
set -euo pipefail

SRC_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd -P)"
OUT_DIR="${1:-}"
if [[ -z "$OUT_DIR" ]]; then
  printf 'Usage: %s <output_dir>\n' "$0" >&2
  exit 1
fi

CC_BIN="${CC:-cc}"
if ! command -v "$CC_BIN" >/dev/null 2>&1; then
  printf 'error: C compiler (%s) not found.\n' "$CC_BIN" >&2
  exit 1
fi
if ! command -v glslangValidator >/dev/null 2>&1; then
  printf 'error: glslangValidator not found (install glslang).\n' >&2
  exit 1
fi

VK_INC=""
for cand in "${VULKAN_HEADERS_INCLUDE:-}" /usr/include /usr/local/include; do
  [[ -n "$cand" ]] || continue
  if [[ -f "$cand/vulkan/vulkan_core.h" && -f "$cand/vulkan/vk_layer.h" ]] && \
     grep -q 'VK_EXT_DESCRIPTOR_HEAP_EXTENSION_NAME' "$cand/vulkan/vulkan_core.h" 2>/dev/null; then
    VK_INC="$cand"
    break
  fi
done

if [[ -z "$VK_INC" ]]; then
  printf 'error: Vulkan headers with VK_EXT_descriptor_heap support not found.\n' >&2
  printf 'Install vulkan-headers (1.4.304+ / VK_EXT_descriptor_heap) or set VULKAN_HEADERS_INCLUDE=/path/to/include.\n' >&2
  exit 1
fi

mkdir -p "$OUT_DIR"
OUT_DIR="$(cd "$OUT_DIR" && pwd -P)"

glslangValidator -V -S comp --target-env vulkan1.3 --vn place_spv \
  -o "$OUT_DIR/sampler_place.h" "$SRC_DIR/sampler_place.comp.txt"

"$CC_BIN" -shared -fPIC -O2 -Wall -Wextra -fvisibility=hidden \
  -I"$VK_INC" -I"$OUT_DIR" \
  -o "$OUT_DIR/liblarp_sampler_pin.so" \
  "$SRC_DIR/sampler_pin_layer.c" \
  -lpthread

sed "s|@LIBRARY@|$OUT_DIR/liblarp_sampler_pin.so|g" \
  "$SRC_DIR/VkLayer_larp_sampler_pin.json.in" > "$OUT_DIR/VkLayer_larp_sampler_pin.json"

printf 'Built NVIDIA sampler-pin Vulkan layer at %s\n' "$OUT_DIR/liblarp_sampler_pin.so"
