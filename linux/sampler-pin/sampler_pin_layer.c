/*
 * SPDX-License-Identifier: MIT
 *
 * Minimal standalone Vulkan layer for Linux NVIDIA (Proton / vkd3d-proton):
 * Pins VK_EXT_descriptor_heap embedded static samplers (pEmbeddedSampler) to
 * deterministic slots across launches using LARP_SAMPLER_PLACES=<file>.
 *
 * Without deterministic sampler ordering, parallel pipeline workers hand
 * static samplers to the NVIDIA driver in a different order on each launch;
 * because NVIDIA bakes those embedded sampler indices into compute pipeline
 * cache keys, heavy compute pipelines miss the driver disk cache and
 * recompile on every startup.
 *
 * Adapted from the sampler-places pinning technique in VIctory-xmem's
 * MIT-licensed nvidia/um-layer/um_layer.c, stripped down to a standalone
 * sampler-only layer with no memory, sparse-binding, or swapchain hooks.
 */

#define _GNU_SOURCE
#include <vulkan/vulkan.h>
#include <vulkan/vk_layer.h>

#include <pthread.h>
#include <stdbool.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "sampler_place.h"

#define EXPORT __attribute__((visibility("default")))

/* Dispatch key: first pointer-sized word of a dispatchable Vulkan handle. */
static inline uintptr_t
dispatch_key(const void *handle)
{
   return *(const uintptr_t *)handle;
}

static uint64_t
fnv1a(const void *data, size_t len)
{
   const uint8_t *p = (const uint8_t *)data;
   uint64_t h = 0xcbf29ce484222325ull;
   for (size_t i = 0; i < len; i++) {
      h ^= p[i];
      h *= 0x100000001b3ull;
   }
   return h ? h : 1;
}

static const void *
find_pnext(const void *pnext, VkStructureType stype)
{
   for (const VkBaseInStructure *s = (const VkBaseInStructure *)pnext; s; s = s->pNext) {
      if (s->sType == stype)
         return s;
   }
   return NULL;
}

/* Open-addressing hash set for uint64_t keys (protected by caller's lock). */
typedef struct {
   uint64_t *keys;
   size_t cap;
   size_t count;
} HashSet;

static bool
set_has(const HashSet *s, uint64_t k)
{
   if (!s->cap)
      return false;
   size_t mask = s->cap - 1;
   for (size_t idx = (size_t)k & mask;; idx = (idx + 1) & mask) {
      if (s->keys[idx] == 0)
         return false;
      if (s->keys[idx] == k)
         return true;
   }
}

static void
set_add(HashSet *s, uint64_t k)
{
   if (set_has(s, k))
      return;
   if (s->count * 2 >= s->cap) {
      size_t ncap = s->cap ? s->cap * 2 : 128;
      uint64_t *nkeys = calloc(ncap, sizeof(uint64_t));
      if (!nkeys)
         return;
      size_t mask = ncap - 1;
      for (size_t i = 0; i < s->cap; i++) {
         if (s->keys[i]) {
            size_t idx = (size_t)s->keys[i] & mask;
            while (nkeys[idx])
               idx = (idx + 1) & mask;
            nkeys[idx] = s->keys[i];
         }
      }
      free(s->keys);
      s->keys = nkeys;
      s->cap = ncap;
   }
   size_t mask = s->cap - 1;
   size_t idx = (size_t)k & mask;
   while (s->keys[idx])
      idx = (idx + 1) & mask;
   s->keys[idx] = k;
   s->count++;
}

typedef struct Instance {
   uintptr_t key;
   VkInstance instance;
   PFN_vkGetInstanceProcAddr gipa;
   PFN_vkDestroyInstance DestroyInstance;
   struct Instance *next;
} Instance;

typedef struct Device {
   uintptr_t key;
   VkDevice device;
   PFN_vkGetDeviceProcAddr gdpa;
   PFN_vkDestroyDevice DestroyDevice;
   PFN_vkCreateComputePipelines CreateComputePipelines;
   PFN_vkCreateGraphicsPipelines CreateGraphicsPipelines;
   PFN_vkDestroyPipeline DestroyPipeline;
   bool descriptor_heap;
   VkPipeline *pinned;
   size_t pinned_count;
   struct Device *next;
} Device;

static pthread_mutex_t objects_lock = PTHREAD_MUTEX_INITIALIZER;
static Instance *instances_head = NULL;
static Device *devices_head = NULL;

static pthread_mutex_t places_lock = PTHREAD_MUTEX_INITIALIZER;
static HashSet places_seen = {0};

static Instance *
instance_of(const void *handle)
{
   uintptr_t k = dispatch_key(handle);
   pthread_mutex_lock(&objects_lock);
   Instance *cur = instances_head;
   while (cur && cur->key != k)
      cur = cur->next;
   pthread_mutex_unlock(&objects_lock);
   return cur;
}

static Device *
device_of(const void *handle)
{
   uintptr_t k = dispatch_key(handle);
   pthread_mutex_lock(&objects_lock);
   Device *cur = devices_head;
   while (cur && cur->key != k)
      cur = cur->next;
   pthread_mutex_unlock(&objects_lock);
   return cur;
}

static VkLayerInstanceCreateInfo *
instance_chain(const VkInstanceCreateInfo *info, VkLayerFunction func)
{
   for (VkLayerInstanceCreateInfo *c = (VkLayerInstanceCreateInfo *)info->pNext; c;
        c = (VkLayerInstanceCreateInfo *)c->pNext) {
      if (c->sType == VK_STRUCTURE_TYPE_LOADER_INSTANCE_CREATE_INFO && c->function == func)
         return c;
   }
   return NULL;
}

static VkLayerDeviceCreateInfo *
device_chain(const VkDeviceCreateInfo *info, VkLayerFunction func)
{
   for (VkLayerDeviceCreateInfo *c = (VkLayerDeviceCreateInfo *)info->pNext; c;
        c = (VkLayerDeviceCreateInfo *)c->pNext) {
      if (c->sType == VK_STRUCTURE_TYPE_LOADER_DEVICE_CREATE_INFO && c->function == func)
         return c;
   }
   return NULL;
}

static const char *
places_file(void)
{
   const char *f = getenv("LARP_SAMPLER_PLACES");
   return (f && *f) ? f : NULL;
}

static bool
place_line(const VkSamplerCreateInfo *sc, char *out, size_t room)
{
   int reduction = -1;
   for (const VkBaseInStructure *c = (const VkBaseInStructure *)sc->pNext; c; c = c->pNext) {
      if (c->sType == VK_STRUCTURE_TYPE_SAMPLER_REDUCTION_MODE_CREATE_INFO)
         reduction = ((const VkSamplerReductionModeCreateInfo *)c)->reductionMode;
      else
         return false;
   }
   uint32_t lod[3], aniso;
   memcpy(&lod[0], &sc->mipLodBias, 4);
   memcpy(&lod[1], &sc->minLod, 4);
   memcpy(&lod[2], &sc->maxLod, 4);
   memcpy(&aniso, &sc->maxAnisotropy, 4);
   snprintf(out, room, "%u %d %d %d %d %d %d %08x %u %08x %u %d %08x %08x %d %u %d", sc->flags, sc->magFilter,
            sc->minFilter, sc->mipmapMode, sc->addressModeU, sc->addressModeV, sc->addressModeW, lod[0],
            sc->anisotropyEnable, aniso, sc->compareEnable, sc->compareOp, lod[1], lod[2], sc->borderColor,
            sc->unnormalizedCoordinates, reduction);
   return true;
}

static bool
place_parse(const char *l, VkSamplerCreateInfo *sc, VkSamplerReductionModeCreateInfo *red)
{
   unsigned flags, ae, ce, un, lod0, lod1, lod2, aniso;
   int mag, min, mip, u, v, w, op, border, reduction;
   if (sscanf(l, "%u %d %d %d %d %d %d %x %u %x %u %d %x %x %d %u %d", &flags, &mag, &min, &mip, &u, &v, &w, &lod0,
              &ae, &aniso, &ce, &op, &lod1, &lod2, &border, &un, &reduction) != 17)
      return false;
   memset(sc, 0, sizeof(*sc));
   sc->sType = VK_STRUCTURE_TYPE_SAMPLER_CREATE_INFO;
   sc->flags = flags;
   sc->magFilter = (VkFilter)mag;
   sc->minFilter = (VkFilter)min;
   sc->mipmapMode = (VkSamplerMipmapMode)mip;
   sc->addressModeU = (VkSamplerAddressMode)u;
   sc->addressModeV = (VkSamplerAddressMode)v;
   sc->addressModeW = (VkSamplerAddressMode)w;
   memcpy(&sc->mipLodBias, &lod0, 4);
   sc->anisotropyEnable = ae;
   memcpy(&sc->maxAnisotropy, &aniso, 4);
   sc->compareEnable = ce;
   sc->compareOp = (VkCompareOp)op;
   memcpy(&sc->minLod, &lod1, 4);
   memcpy(&sc->maxLod, &lod2, 4);
   sc->borderColor = (VkBorderColor)border;
   sc->unnormalizedCoordinates = un;
   if (reduction >= 0) {
      memset(red, 0, sizeof(*red));
      red->sType = VK_STRUCTURE_TYPE_SAMPLER_REDUCTION_MODE_CREATE_INFO;
      red->reductionMode = (VkSamplerReductionMode)reduction;
      sc->pNext = red;
   }
   return true;
}

static void
places_note(const VkPipelineShaderStageCreateInfo *st)
{
   const char *file = places_file();
   if (!file)
      return;
   const VkShaderDescriptorSetAndBindingMappingInfoEXT *m =
      (const VkShaderDescriptorSetAndBindingMappingInfoEXT *)find_pnext(
         st->pNext, VK_STRUCTURE_TYPE_SHADER_DESCRIPTOR_SET_AND_BINDING_MAPPING_INFO_EXT);
   for (uint32_t i = 0; m && i < m->mappingCount; i++) {
      const VkDescriptorSetAndBindingMappingEXT *c = &m->pMappings[i];
      const VkSamplerCreateInfo *sc =
         c->source == VK_DESCRIPTOR_MAPPING_SOURCE_HEAP_WITH_CONSTANT_OFFSET_EXT
            ? c->sourceData.constantOffset.pEmbeddedSampler
         : c->source == VK_DESCRIPTOR_MAPPING_SOURCE_HEAP_WITH_PUSH_INDEX_EXT
            ? c->sourceData.pushIndex.pEmbeddedSampler
         : c->source == VK_DESCRIPTOR_MAPPING_SOURCE_HEAP_WITH_INDIRECT_INDEX_EXT
            ? c->sourceData.indirectIndex.pEmbeddedSampler
            : NULL;
      char l[256];
      if (!sc || !place_line(sc, l, sizeof(l)))
         continue;
      const uint64_t h = fnv1a(l, strlen(l));
      pthread_mutex_lock(&places_lock);
      if (!set_has(&places_seen, h)) {
         set_add(&places_seen, h);
         FILE *f = fopen(file, "a");
         if (f) {
            fprintf(f, "%s\n", l);
            fclose(f);
         }
      }
      pthread_mutex_unlock(&places_lock);
   }
}

static void
places_start(Device *d)
{
   const char *file = places_file();
   if (!file || !d->descriptor_heap || !d->CreateComputePipelines)
      return;
   FILE *f = fopen(file, "r");
   if (!f)
      return;

   char l[256];
   uint64_t made = 0, refused = 0;
   HashSet local_seen = {0};
   size_t pinned_cap = 0;

   while (fgets(l, sizeof(l), f)) {
      l[strcspn(l, "\r\n")] = 0;
      VkSamplerCreateInfo sc;
      VkSamplerReductionModeCreateInfo red;
      if (!place_parse(l, &sc, &red))
         continue;
      const uint64_t h = fnv1a(l, strlen(l));
      if (set_has(&local_seen, h))
         continue;
      set_add(&local_seen, h);

      pthread_mutex_lock(&places_lock);
      set_add(&places_seen, h);
      pthread_mutex_unlock(&places_lock);

      VkDescriptorSetAndBindingMappingEXT maps[3];
      memset(maps, 0, sizeof(maps));
      for (int i = 0; i < 3; i++) {
         maps[i].sType = VK_STRUCTURE_TYPE_DESCRIPTOR_SET_AND_BINDING_MAPPING_EXT;
         maps[i].descriptorSet = 0;
         maps[i].firstBinding = (uint32_t)i;
         maps[i].bindingCount = 1;
      }
      maps[0].resourceMask = VK_SPIRV_RESOURCE_TYPE_SAMPLER_BIT_EXT;
      maps[0].source = VK_DESCRIPTOR_MAPPING_SOURCE_HEAP_WITH_CONSTANT_OFFSET_EXT;
      maps[0].sourceData.constantOffset.pEmbeddedSampler = &sc;
      maps[1].resourceMask = VK_SPIRV_RESOURCE_TYPE_SAMPLED_IMAGE_BIT_EXT;
      maps[1].source = VK_DESCRIPTOR_MAPPING_SOURCE_HEAP_WITH_CONSTANT_OFFSET_EXT;
      maps[2].resourceMask = VK_SPIRV_RESOURCE_TYPE_READ_WRITE_STORAGE_BUFFER_BIT_EXT;
      maps[2].source = VK_DESCRIPTOR_MAPPING_SOURCE_PUSH_ADDRESS_EXT;
      maps[2].sourceData.pushAddressOffset = 0;

      VkShaderDescriptorSetAndBindingMappingInfoEXT mi = {
         .sType = VK_STRUCTURE_TYPE_SHADER_DESCRIPTOR_SET_AND_BINDING_MAPPING_INFO_EXT,
         .pNext = NULL,
         .mappingCount = 3,
         .pMappings = maps,
      };
      VkShaderModuleCreateInfo code = {
         .sType = VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO,
         .pNext = &mi,
         .flags = 0,
         .codeSize = sizeof(place_spv),
         .pCode = place_spv,
      };
      VkPipelineCreateFlags2CreateInfo flags2 = {
         .sType = VK_STRUCTURE_TYPE_PIPELINE_CREATE_FLAGS_2_CREATE_INFO,
         .pNext = NULL,
         .flags = VK_PIPELINE_CREATE_2_DESCRIPTOR_HEAP_BIT_EXT,
      };
      VkComputePipelineCreateInfo ci;
      memset(&ci, 0, sizeof(ci));
      ci.sType = VK_STRUCTURE_TYPE_COMPUTE_PIPELINE_CREATE_INFO;
      ci.pNext = &flags2;
      ci.stage.sType = VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO;
      ci.stage.pNext = &code;
      ci.stage.stage = VK_SHADER_STAGE_COMPUTE_BIT;
      ci.stage.module = VK_NULL_HANDLE;
      ci.stage.pName = "main";

      VkPipeline p = VK_NULL_HANDLE;
      if (d->CreateComputePipelines(d->device, VK_NULL_HANDLE, 1, &ci, NULL, &p) == VK_SUCCESS) {
         if (d->pinned_count == pinned_cap) {
            pinned_cap = pinned_cap ? pinned_cap * 2 : 64;
            VkPipeline *grown = realloc(d->pinned, pinned_cap * sizeof(VkPipeline));
            if (grown)
               d->pinned = grown;
         }
         if (d->pinned && d->pinned_count < pinned_cap)
            d->pinned[d->pinned_count++] = p;
         made++;
      } else {
         refused++;
      }
   }

   fclose(f);
   free(local_seen.keys);
   fprintf(stderr, "larp-sampler-pin: %llu listed samplers given their places, %llu refused (%s)\n",
           (unsigned long long)made, (unsigned long long)refused, file);
}

static VKAPI_ATTR VkResult VKAPI_CALL
layer_CreateInstance(const VkInstanceCreateInfo *info, const VkAllocationCallbacks *alloc, VkInstance *out)
{
   VkLayerInstanceCreateInfo *chain = instance_chain(info, VK_LAYER_LINK_INFO);
   if (!chain || !chain->u.pLayerInfo)
      return VK_ERROR_INITIALIZATION_FAILED;
   PFN_vkGetInstanceProcAddr gipa = chain->u.pLayerInfo->pfnNextGetInstanceProcAddr;
   PFN_vkCreateInstance create = (PFN_vkCreateInstance)gipa(VK_NULL_HANDLE, "vkCreateInstance");
   chain->u.pLayerInfo = chain->u.pLayerInfo->pNext;
   VkResult r = create(info, alloc, out);
   if (r != VK_SUCCESS)
      return r;

   Instance *i = calloc(1, sizeof(*i));
   if (!i)
      return VK_ERROR_OUT_OF_HOST_MEMORY;
   i->key = dispatch_key(*out);
   i->instance = *out;
   i->gipa = gipa;
   i->DestroyInstance = (PFN_vkDestroyInstance)gipa(*out, "vkDestroyInstance");

   pthread_mutex_lock(&objects_lock);
   i->next = instances_head;
   instances_head = i;
   pthread_mutex_unlock(&objects_lock);
   return VK_SUCCESS;
}

static VKAPI_ATTR void VKAPI_CALL
layer_DestroyInstance(VkInstance instance, const VkAllocationCallbacks *alloc)
{
   if (!instance)
      return;
   uintptr_t k = dispatch_key(instance);
   pthread_mutex_lock(&objects_lock);
   Instance **pp = &instances_head;
   while (*pp && (*pp)->key != k)
      pp = &(*pp)->next;
   Instance *i = *pp;
   if (i)
      *pp = i->next;
   pthread_mutex_unlock(&objects_lock);
   if (!i)
      return;
   i->DestroyInstance(instance, alloc);
   free(i);
}

static VKAPI_ATTR VkResult VKAPI_CALL
layer_CreateDevice(VkPhysicalDevice physical, const VkDeviceCreateInfo *info, const VkAllocationCallbacks *alloc,
                   VkDevice *out)
{
   Instance *inst = instance_of(physical);
   VkLayerDeviceCreateInfo *chain = device_chain(info, VK_LAYER_LINK_INFO);
   if (!inst || !chain || !chain->u.pLayerInfo)
      return VK_ERROR_INITIALIZATION_FAILED;

   PFN_vkGetInstanceProcAddr gipa = chain->u.pLayerInfo->pfnNextGetInstanceProcAddr;
   PFN_vkGetDeviceProcAddr gdpa = chain->u.pLayerInfo->pfnNextGetDeviceProcAddr;
   PFN_vkCreateDevice create = (PFN_vkCreateDevice)gipa(inst->instance, "vkCreateDevice");
   chain->u.pLayerInfo = chain->u.pLayerInfo->pNext;

   VkResult r = create(physical, info, alloc, out);
   if (r != VK_SUCCESS)
      return r;

   bool has_desc_heap = false;
   for (uint32_t i = 0; i < info->enabledExtensionCount; i++) {
      if (!strcmp(info->ppEnabledExtensionNames[i], VK_EXT_DESCRIPTOR_HEAP_EXTENSION_NAME)) {
         has_desc_heap = true;
         break;
      }
   }

   Device *d = calloc(1, sizeof(*d));
   if (!d)
      return VK_ERROR_OUT_OF_HOST_MEMORY;
   d->key = dispatch_key(*out);
   d->device = *out;
   d->gdpa = gdpa;
   d->descriptor_heap = has_desc_heap;
   d->DestroyDevice = (PFN_vkDestroyDevice)gdpa(*out, "vkDestroyDevice");
   d->CreateComputePipelines = (PFN_vkCreateComputePipelines)gdpa(*out, "vkCreateComputePipelines");
   d->CreateGraphicsPipelines = (PFN_vkCreateGraphicsPipelines)gdpa(*out, "vkCreateGraphicsPipelines");
   d->DestroyPipeline = (PFN_vkDestroyPipeline)gdpa(*out, "vkDestroyPipeline");

   places_start(d);

   pthread_mutex_lock(&objects_lock);
   d->next = devices_head;
   devices_head = d;
   pthread_mutex_unlock(&objects_lock);
   return VK_SUCCESS;
}

static VKAPI_ATTR void VKAPI_CALL
layer_DestroyDevice(VkDevice device, const VkAllocationCallbacks *alloc)
{
   if (!device)
      return;
   uintptr_t k = dispatch_key(device);
   pthread_mutex_lock(&objects_lock);
   Device **pp = &devices_head;
   while (*pp && (*pp)->key != k)
      pp = &(*pp)->next;
   Device *d = *pp;
   if (d)
      *pp = d->next;
   pthread_mutex_unlock(&objects_lock);
   if (!d)
      return;
   if (d->DestroyPipeline) {
      for (size_t i = 0; i < d->pinned_count; i++)
         d->DestroyPipeline(device, d->pinned[i], NULL);
   }
   free(d->pinned);
   d->DestroyDevice(device, alloc);
   free(d);
}

static VKAPI_ATTR VkResult VKAPI_CALL
layer_CreateComputePipelines(VkDevice device, VkPipelineCache cache, uint32_t count,
                             const VkComputePipelineCreateInfo *infos, const VkAllocationCallbacks *alloc,
                             VkPipeline *out)
{
   Device *d = device_of(device);
   if (d && d->descriptor_heap) {
      for (uint32_t i = 0; i < count; i++)
         places_note(&infos[i].stage);
   }
   return d->CreateComputePipelines(device, cache, count, infos, alloc, out);
}

static VKAPI_ATTR VkResult VKAPI_CALL
layer_CreateGraphicsPipelines(VkDevice device, VkPipelineCache cache, uint32_t count,
                              const VkGraphicsPipelineCreateInfo *infos, const VkAllocationCallbacks *alloc,
                              VkPipeline *out)
{
   Device *d = device_of(device);
   if (d && d->descriptor_heap) {
      for (uint32_t i = 0; i < count; i++)
         for (uint32_t k = 0; k < infos[i].stageCount; k++)
            places_note(&infos[i].pStages[k]);
   }
   return d->CreateGraphicsPipelines(device, cache, count, infos, alloc, out);
}

static PFN_vkVoidFunction device_function(const char *name);

static VKAPI_ATTR PFN_vkVoidFunction VKAPI_CALL
layer_GetDeviceProcAddr(VkDevice device, const char *name)
{
   PFN_vkVoidFunction f = device_function(name);
   if (f)
      return f;
   Device *d = device ? device_of(device) : NULL;
   return d ? d->gdpa(device, name) : NULL;
}

static PFN_vkVoidFunction
device_function(const char *name)
{
   if (!strcmp(name, "vkGetDeviceProcAddr"))
      return (PFN_vkVoidFunction)layer_GetDeviceProcAddr;
   if (!strcmp(name, "vkDestroyDevice"))
      return (PFN_vkVoidFunction)layer_DestroyDevice;
   if (!strcmp(name, "vkCreateComputePipelines"))
      return (PFN_vkVoidFunction)layer_CreateComputePipelines;
   if (!strcmp(name, "vkCreateGraphicsPipelines"))
      return (PFN_vkVoidFunction)layer_CreateGraphicsPipelines;
   return NULL;
}

static VKAPI_ATTR PFN_vkVoidFunction VKAPI_CALL
layer_GetInstanceProcAddr(VkInstance instance, const char *name)
{
   if (!strcmp(name, "vkGetInstanceProcAddr"))
      return (PFN_vkVoidFunction)layer_GetInstanceProcAddr;
   if (!strcmp(name, "vkCreateInstance"))
      return (PFN_vkVoidFunction)layer_CreateInstance;
   if (!strcmp(name, "vkDestroyInstance"))
      return (PFN_vkVoidFunction)layer_DestroyInstance;
   if (!strcmp(name, "vkCreateDevice"))
      return (PFN_vkVoidFunction)layer_CreateDevice;
   PFN_vkVoidFunction f = device_function(name);
   if (f)
      return f;
   Instance *i = instance ? instance_of(instance) : NULL;
   return i ? i->gipa(instance, name) : NULL;
}

EXPORT VKAPI_ATTR VkResult VKAPI_CALL
vkNegotiateLoaderLayerInterfaceVersion(VkNegotiateLayerInterface *v)
{
   if (v->loaderLayerInterfaceVersion > 2)
      v->loaderLayerInterfaceVersion = 2;
   v->pfnGetInstanceProcAddr = layer_GetInstanceProcAddr;
   v->pfnGetDeviceProcAddr = layer_GetDeviceProcAddr;
   v->pfnGetPhysicalDeviceProcAddr = NULL;
   return VK_SUCCESS;
}

EXPORT VKAPI_ATTR PFN_vkVoidFunction VKAPI_CALL
larp_sampler_pin_GetInstanceProcAddr(VkInstance instance, const char *name)
{
   return layer_GetInstanceProcAddr(instance, name);
}

EXPORT VKAPI_ATTR PFN_vkVoidFunction VKAPI_CALL
larp_sampler_pin_GetDeviceProcAddr(VkDevice device, const char *name)
{
   return layer_GetDeviceProcAddr(device, name);
}
