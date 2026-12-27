/* Optional Vulkan Video ABI bridge. Run only on request, in the probe
 * process. Query decode profiles without creating a logical device. */
#if __has_include(<vulkan/vulkan.h>)
#define VK_NO_PROTOTYPES
#include <vulkan/vulkan.h>
#endif
#if defined(VK_KHR_video_decode_av1)
#include <dlfcn.h>
static void vk_profile(Buf *out, PFN_vkGetPhysicalDeviceVideoCapabilitiesKHR caps,
                       VkPhysicalDevice gpu, VkVideoCodecOperationFlagBitsKHR op,
                       const char *family, const char *name, int depth,
                       void *profile, void *details)
{
    VkVideoComponentBitDepthFlagBitsKHR bits = depth == 8 ?
        VK_VIDEO_COMPONENT_BIT_DEPTH_8_BIT_KHR : VK_VIDEO_COMPONENT_BIT_DEPTH_10_BIT_KHR;
    VkVideoProfileInfoKHR info = {
        .sType = VK_STRUCTURE_TYPE_VIDEO_PROFILE_INFO_KHR, .pNext = profile,
        .videoCodecOperation = op, .chromaSubsampling = VK_VIDEO_CHROMA_SUBSAMPLING_420_BIT_KHR,
        .lumaBitDepth = bits, .chromaBitDepth = bits
    };
    VkVideoDecodeCapabilitiesKHR decode = {
        .sType = VK_STRUCTURE_TYPE_VIDEO_DECODE_CAPABILITIES_KHR, .pNext = details
    };
    VkVideoCapabilitiesKHR result = {
        .sType = VK_STRUCTURE_TYPE_VIDEO_CAPABILITIES_KHR, .pNext = &decode
    };
    if (caps(gpu, &info, &result) == VK_SUCCESS)
        buf_addf(out, "%s{\"family\":\"%s\",\"name\":\"%s\",\"depths\":%u,\"width\":%u,\"height\":%u}",
                 out->len ? "," : "", family, name, 1u << depth,
                 result.maxCodedExtent.width, result.maxCodedExtent.height);
}

static void vk_device(Buf *out, VkPhysicalDevice gpu, PFN_vkGetPhysicalDeviceProperties props,
                      PFN_vkEnumerateDeviceExtensionProperties list, PFN_vkGetPhysicalDeviceVideoCapabilitiesKHR caps)
{
    VkPhysicalDeviceProperties p;
    props(gpu, &p);
    if (p.deviceType == VK_PHYSICAL_DEVICE_TYPE_CPU)
        return;
    uint32_t count = 0;
    if (list(gpu, NULL, &count, NULL) != VK_SUCCESS || !count || count > 4096)
        return;
    VkExtensionProperties *extensions = calloc(count, sizeof(*extensions));
    if (!extensions || list(gpu, NULL, &count, extensions) != VK_SUCCESS) {
        free(extensions);
        return;
    }
    Buf profiles;
    buf_init(&profiles);
    for (uint32_t j = 0; j < count; ++j) {
        const char *ext = extensions[j].extensionName;
        if (!strcmp(ext, VK_KHR_VIDEO_DECODE_H264_EXTENSION_NAME)) {
            VkVideoDecodeH264CapabilitiesKHR d = {.sType=VK_STRUCTURE_TYPE_VIDEO_DECODE_H264_CAPABILITIES_KHR};
            VkVideoDecodeH264ProfileInfoKHR v = {.sType=VK_STRUCTURE_TYPE_VIDEO_DECODE_H264_PROFILE_INFO_KHR,
                .pictureLayout=VK_VIDEO_DECODE_H264_PICTURE_LAYOUT_PROGRESSIVE_KHR};
            const StdVideoH264ProfileIdc ids[] = {STD_VIDEO_H264_PROFILE_IDC_BASELINE,STD_VIDEO_H264_PROFILE_IDC_MAIN,STD_VIDEO_H264_PROFILE_IDC_HIGH};
            const char *names[] = {"Baseline","Main","High"};
            for (int k=0;k<3;++k) {
                v.stdProfileIdc=ids[k];
                vk_profile(&profiles,caps,gpu,VK_VIDEO_CODEC_OPERATION_DECODE_H264_BIT_KHR,"h264",names[k],8,&v,&d);
            }
        }
        if (!strcmp(ext,VK_KHR_VIDEO_DECODE_H265_EXTENSION_NAME)) {
            VkVideoDecodeH265CapabilitiesKHR d = {.sType=VK_STRUCTURE_TYPE_VIDEO_DECODE_H265_CAPABILITIES_KHR};
            VkVideoDecodeH265ProfileInfoKHR v = {.sType=VK_STRUCTURE_TYPE_VIDEO_DECODE_H265_PROFILE_INFO_KHR,
                .stdProfileIdc=STD_VIDEO_H265_PROFILE_IDC_MAIN};
            vk_profile(&profiles,caps,gpu,VK_VIDEO_CODEC_OPERATION_DECODE_H265_BIT_KHR,"hevc","Main",8,&v,&d);
            v.stdProfileIdc=STD_VIDEO_H265_PROFILE_IDC_MAIN_10;
            vk_profile(&profiles,caps,gpu,VK_VIDEO_CODEC_OPERATION_DECODE_H265_BIT_KHR,"hevc","Main 10",10,&v,&d);
        }
        if (!strcmp(ext,VK_KHR_VIDEO_DECODE_AV1_EXTENSION_NAME)) {
            VkVideoDecodeAV1CapabilitiesKHR d = {.sType=VK_STRUCTURE_TYPE_VIDEO_DECODE_AV1_CAPABILITIES_KHR};
            VkVideoDecodeAV1ProfileInfoKHR v = {.sType=VK_STRUCTURE_TYPE_VIDEO_DECODE_AV1_PROFILE_INFO_KHR,
                .stdProfile=STD_VIDEO_AV1_PROFILE_MAIN};
            for (int b=8;b<=10;b+=2)
                vk_profile(&profiles,caps,gpu,VK_VIDEO_CODEC_OPERATION_DECODE_AV1_BIT_KHR,"av01","Main",b,&v,&d);
        }
#ifdef VK_KHR_video_decode_vp9
        if (!strcmp(ext,VK_KHR_VIDEO_DECODE_VP9_EXTENSION_NAME)) {
            VkVideoDecodeVP9CapabilitiesKHR d = {.sType=VK_STRUCTURE_TYPE_VIDEO_DECODE_VP9_CAPABILITIES_KHR};
            VkVideoDecodeVP9ProfileInfoKHR v = {.sType=VK_STRUCTURE_TYPE_VIDEO_DECODE_VP9_PROFILE_INFO_KHR,
                .stdProfile=STD_VIDEO_VP9_PROFILE_0};
            vk_profile(&profiles,caps,gpu,VK_VIDEO_CODEC_OPERATION_DECODE_VP9_BIT_KHR,"vp9.0","0",8,&v,&d);
            v.stdProfile=STD_VIDEO_VP9_PROFILE_2;
            vk_profile(&profiles,caps,gpu,VK_VIDEO_CODEC_OPERATION_DECODE_VP9_BIT_KHR,"vp9.2","2",10,&v,&d);
        }
#endif
    }
    if (profiles.len && !profiles.oom) {
        buf_addf(out,"%s{\"kind\":\"vulkan\",\"name\":",out->len?",":"");
        buf_add_json_string(out,p.deviceName);
        buf_addf(out,",\"driver\":\"0x%x\",\"profiles\":[%s]}",p.driverVersion,profiles.data);
    }
    free(profiles.data);
    free(extensions);
}

static void vk_probe(Buf *out)
{
    void *lib=dlopen("libvulkan.so.1", RTLD_LOCAL|RTLD_NOW);
    if (!lib) return;
    PFN_vkGetInstanceProcAddr get=(PFN_vkGetInstanceProcAddr)dlsym(lib,"vkGetInstanceProcAddr");
    PFN_vkCreateInstance create=get?(PFN_vkCreateInstance)get(NULL,"vkCreateInstance"):NULL;
    VkApplicationInfo app={.sType=VK_STRUCTURE_TYPE_APPLICATION_INFO,.apiVersion=VK_API_VERSION_1_3};
    VkInstanceCreateInfo info={.sType=VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO,.pApplicationInfo=&app};
    VkInstance instance;
    if (create && create(&info,NULL,&instance)==VK_SUCCESS) {
#define LOAD(name) (PFN_vk##name)get(instance,"vk"#name)
        PFN_vkDestroyInstance destroy=LOAD(DestroyInstance);
        PFN_vkEnumeratePhysicalDevices enumerate=LOAD(EnumeratePhysicalDevices);
        PFN_vkGetPhysicalDeviceVideoCapabilitiesKHR caps=LOAD(GetPhysicalDeviceVideoCapabilitiesKHR);
        PFN_vkGetPhysicalDeviceProperties props=LOAD(GetPhysicalDeviceProperties);
        PFN_vkEnumerateDeviceExtensionProperties list=LOAD(EnumerateDeviceExtensionProperties);
#undef LOAD
        uint32_t n=32;
        VkPhysicalDevice devices[32];
        if (enumerate && caps && props && list && enumerate(instance,&n,devices)==VK_SUCCESS)
            for (uint32_t i=0;i<n;++i) vk_device(out,devices[i],props,list,caps);
        if (destroy) destroy(instance,NULL);
    }
    dlclose(lib);
}
#else
static void vk_probe(Buf *out) { (void)out; }
#endif
