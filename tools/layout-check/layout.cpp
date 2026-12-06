// Prints the same LAYOUT lines as the Rust ffi tests, measured from the SDK headers.
#define _ALLOW_KEYWORD_MACROS
#include <cassert>
#include <cstddef>
#include <cstdint>
#include <cstdio>
#include <cstring>
#include <new>
#include <string>
#include <type_traits>
#include <vector>

// Lets offsetof and the default dump reach ViewportHandle::value.
#define private public
#include <sl.h>
#include <sl_dlss_g.h>
#include <sl_pcl.h>
#include <sl_reflex.h>
#undef private

#include <nvsdk_ngx_helpers_d3d.h>

using namespace sl;

static void hex(const char* name, const void* data, size_t size)
{
    printf("LAYOUT %s = ", name);
    for (size_t i = 0; i < size; i++)
        printf("%02x", static_cast<const unsigned char*>(data)[i]);
    printf("\n");
}

static void guid(const char* name, const StructType& t)
{
    printf("LAYOUT %s.guid %08x-%04x-%04x-", name, t.data1, t.data2, t.data3);
    for (uint8_t b : t.data4)
        printf("%02x", b);
    printf("\n");
}

// Built in zeroed storage so members without initialisers read as 0, like the Rust Default.
template <class T> const T& defaults()
{
    alignas(T) static unsigned char storage[sizeof(T)] = {};
    static T* value = new (storage) T();
    return *value;
}

#define TYPE(T) printf("LAYOUT %s %zu %zu\n", #T, sizeof(T), alignof(T))
#define FIELD(T, f) printf("LAYOUT %s.%s %zu\n", #T, #f, offsetof(T, f))
#define DEFAULT(T, f) hex(#T "." #f, &defaults<T>().f, sizeof(defaults<T>().f))
#define PLAIN(T, f) FIELD(T, f); DEFAULT(T, f)
#define SL_TYPE(T)                                                   \
    TYPE(T);                                                           \
    guid(#T, T::s_structType);                                         \
    printf("LAYOUT %s.version %zu\n", #T, defaults<T>().structVersion); \
    hex(#T ".base", &defaults<T>(), sizeof(BaseStructure))
#define MEMBER(T, f) FIELD(T, f); DEFAULT(T, f)
#define MEMBER_NO_DEFAULT(T, f) FIELD(T, f)

static void ngx()
{
    TYPE(NVSDK_NGX_Coordinates);
    FIELD(NVSDK_NGX_Coordinates, X);
    FIELD(NVSDK_NGX_Coordinates, Y);
    TYPE(NVSDK_NGX_Dimensions);
    FIELD(NVSDK_NGX_Dimensions, Width);
    FIELD(NVSDK_NGX_Dimensions, Height);
    TYPE(NVSDK_NGX_PathListInfo);
    FIELD(NVSDK_NGX_PathListInfo, Path);
    FIELD(NVSDK_NGX_PathListInfo, Length);
    TYPE(NVSDK_NGX_LoggingInfo);
    FIELD(NVSDK_NGX_LoggingInfo, LoggingCallback);
    FIELD(NVSDK_NGX_LoggingInfo, MinimumLoggingLevel);
    FIELD(NVSDK_NGX_LoggingInfo, DisableOtherLoggingSinks);
    TYPE(NVSDK_NGX_FeatureCommonInfo);
    FIELD(NVSDK_NGX_FeatureCommonInfo, PathListInfo);
    FIELD(NVSDK_NGX_FeatureCommonInfo, InternalData);
    FIELD(NVSDK_NGX_FeatureCommonInfo, LoggingInfo);
    TYPE(NVSDK_NGX_ProjectIdDescription);
    FIELD(NVSDK_NGX_ProjectIdDescription, ProjectId);
    FIELD(NVSDK_NGX_ProjectIdDescription, EngineType);
    FIELD(NVSDK_NGX_ProjectIdDescription, EngineVersion);
    TYPE(NVSDK_NGX_Application_Identifier);
    FIELD(NVSDK_NGX_Application_Identifier, IdentifierType);
    FIELD(NVSDK_NGX_Application_Identifier, v);
    TYPE(NVSDK_NGX_FeatureDiscoveryInfo);
    FIELD(NVSDK_NGX_FeatureDiscoveryInfo, SDKVersion);
    FIELD(NVSDK_NGX_FeatureDiscoveryInfo, FeatureID);
    FIELD(NVSDK_NGX_FeatureDiscoveryInfo, Identifier);
    FIELD(NVSDK_NGX_FeatureDiscoveryInfo, ApplicationDataPath);
    FIELD(NVSDK_NGX_FeatureDiscoveryInfo, FeatureInfo);
    TYPE(NVSDK_NGX_FeatureRequirement);
    FIELD(NVSDK_NGX_FeatureRequirement, FeatureSupported);
    FIELD(NVSDK_NGX_FeatureRequirement, MinHWArchitecture);
    FIELD(NVSDK_NGX_FeatureRequirement, MinOSVersion);
    TYPE(NVSDK_NGX_Result);
    TYPE(NVSDK_NGX_Feature);
    TYPE(NVSDK_NGX_PerfQuality_Value);
    TYPE(NVSDK_NGX_EngineType);
    TYPE(NVSDK_NGX_Logging_Level);

    TYPE(NVSDK_NGX_D3D11_DLSS_Eval_Params);
    FIELD(NVSDK_NGX_D3D11_DLSS_Eval_Params, Feature.pInColor);
    FIELD(NVSDK_NGX_D3D11_DLSS_Eval_Params, Feature.pInOutput);
    FIELD(NVSDK_NGX_D3D11_DLSS_Eval_Params, Feature.InSharpness);
    FIELD(NVSDK_NGX_D3D11_DLSS_Eval_Params, pInDepth);
    FIELD(NVSDK_NGX_D3D11_DLSS_Eval_Params, pInMotionVectors);
    FIELD(NVSDK_NGX_D3D11_DLSS_Eval_Params, InJitterOffsetX);
    FIELD(NVSDK_NGX_D3D11_DLSS_Eval_Params, InJitterOffsetY);
    FIELD(NVSDK_NGX_D3D11_DLSS_Eval_Params, InRenderSubrectDimensions);
    FIELD(NVSDK_NGX_D3D11_DLSS_Eval_Params, InReset);
    FIELD(NVSDK_NGX_D3D11_DLSS_Eval_Params, InMVScaleX);
    FIELD(NVSDK_NGX_D3D11_DLSS_Eval_Params, InMVScaleY);
    FIELD(NVSDK_NGX_D3D11_DLSS_Eval_Params, pInTransparencyMask);
    FIELD(NVSDK_NGX_D3D11_DLSS_Eval_Params, pInExposureTexture);
    FIELD(NVSDK_NGX_D3D11_DLSS_Eval_Params, pInBiasCurrentColorMask);
    FIELD(NVSDK_NGX_D3D11_DLSS_Eval_Params, InColorSubrectBase);
    FIELD(NVSDK_NGX_D3D11_DLSS_Eval_Params, InDepthSubrectBase);
    FIELD(NVSDK_NGX_D3D11_DLSS_Eval_Params, InMVSubrectBase);
    FIELD(NVSDK_NGX_D3D11_DLSS_Eval_Params, InTranslucencySubrectBase);
    FIELD(NVSDK_NGX_D3D11_DLSS_Eval_Params, InBiasCurrentColorSubrectBase);
    FIELD(NVSDK_NGX_D3D11_DLSS_Eval_Params, InOutputSubrectBase);
    FIELD(NVSDK_NGX_D3D11_DLSS_Eval_Params, InPreExposure);
    FIELD(NVSDK_NGX_D3D11_DLSS_Eval_Params, InExposureScale);
    FIELD(NVSDK_NGX_D3D11_DLSS_Eval_Params, InIndicatorInvertXAxis);
    FIELD(NVSDK_NGX_D3D11_DLSS_Eval_Params, InIndicatorInvertYAxis);
    FIELD(NVSDK_NGX_D3D11_DLSS_Eval_Params, GBufferSurface);
    FIELD(NVSDK_NGX_D3D11_DLSS_Eval_Params, InToneMapperType);
    FIELD(NVSDK_NGX_D3D11_DLSS_Eval_Params, pInMotionVectors3D);
    FIELD(NVSDK_NGX_D3D11_DLSS_Eval_Params, pInIsParticleMask);
    FIELD(NVSDK_NGX_D3D11_DLSS_Eval_Params, pInAnimatedTextureMask);
    FIELD(NVSDK_NGX_D3D11_DLSS_Eval_Params, pInDepthHighRes);
    FIELD(NVSDK_NGX_D3D11_DLSS_Eval_Params, pInPositionViewSpace);
    FIELD(NVSDK_NGX_D3D11_DLSS_Eval_Params, InFrameTimeDeltaInMsec);
    FIELD(NVSDK_NGX_D3D11_DLSS_Eval_Params, pInRayTracingHitDistance);
    FIELD(NVSDK_NGX_D3D11_DLSS_Eval_Params, pInMotionVectorsReflections);
}

static void streamline()
{
    TYPE(StructType);
    FIELD(StructType, data1);
    FIELD(StructType, data2);
    FIELD(StructType, data3);
    FIELD(StructType, data4);
    TYPE(BaseStructure);
    FIELD(BaseStructure, next);
    FIELD(BaseStructure, structType);
    FIELD(BaseStructure, structVersion);
    TYPE(uint2);
    FIELD(uint2, x);
    FIELD(uint2, y);
    TYPE(uint3);
    FIELD(uint3, x);
    FIELD(uint3, y);
    FIELD(uint3, z);
    TYPE(float2);
    PLAIN(float2, x);
    PLAIN(float2, y);
    TYPE(float3);
    PLAIN(float3, x);
    PLAIN(float3, y);
    PLAIN(float3, z);
    TYPE(float4);
    PLAIN(float4, x);
    PLAIN(float4, y);
    PLAIN(float4, z);
    PLAIN(float4, w);
    TYPE(float4x4);
    PLAIN(float4x4, row);
    TYPE(Extent);
    PLAIN(Extent, top);
    PLAIN(Extent, left);
    PLAIN(Extent, width);
    PLAIN(Extent, height);
    TYPE(Version);
    PLAIN(Version, major);
    PLAIN(Version, minor);
    PLAIN(Version, build);
    TYPE(APIError);
    FIELD(APIError, hres);
    FIELD(APIError, vkRes);
    TYPE(FrameToken);
    printf("LAYOUT FrameToken.base %zu\n", offsetof(FrameToken, next));
    guid("FrameToken", FrameToken::s_structType);

    TYPE(Result);
    TYPE(LogLevel);
    TYPE(LogType);
    TYPE(ResourceType);
    TYPE(ResourceLifecycle);
    TYPE(PreferenceFlags);
    TYPE(EngineType);
    TYPE(RenderAPI);
    TYPE(FeatureRequirementFlags);
    TYPE(Boolean);
    TYPE(DLSSGMode);
    TYPE(DLSSGFlags);
    TYPE(DLSSGQueueParallelismMode);
    TYPE(DLSSGStatus);
    TYPE(ReflexMode);
    TYPE(PCLHotKey);
    TYPE(PCLMarker);

    SL_TYPE(ResourceAllocationDesc);
    MEMBER(ResourceAllocationDesc, type);
    MEMBER(ResourceAllocationDesc, desc);
    MEMBER(ResourceAllocationDesc, state);
    MEMBER(ResourceAllocationDesc, heap);

    SL_TYPE(Resource);
    MEMBER(Resource, type);
    MEMBER(Resource, native);
    MEMBER(Resource, memory);
    MEMBER(Resource, view);
    MEMBER(Resource, state);
    MEMBER(Resource, width);
    MEMBER(Resource, height);
    MEMBER(Resource, nativeFormat);
    MEMBER(Resource, mipLevels);
    MEMBER(Resource, arrayLayers);
    MEMBER(Resource, gpuVirtualAddress);
    MEMBER(Resource, flags);
    MEMBER(Resource, usage);
    MEMBER(Resource, internalFlags);
    MEMBER(Resource, reserved);

    SL_TYPE(ResourceTag);
    MEMBER(ResourceTag, resource);
    MEMBER(ResourceTag, type);
    MEMBER(ResourceTag, lifecycle);
    MEMBER(ResourceTag, extent);

    SL_TYPE(Preferences);
    MEMBER(Preferences, showConsole);
    MEMBER(Preferences, logLevel);
    MEMBER(Preferences, pathsToPlugins);
    MEMBER(Preferences, numPathsToPlugins);
    MEMBER(Preferences, pathToLogsAndData);
    MEMBER(Preferences, allocateCallback);
    MEMBER(Preferences, releaseCallback);
    MEMBER(Preferences, logMessageCallback);
    MEMBER(Preferences, flags);
    MEMBER(Preferences, featuresToLoad);
    MEMBER(Preferences, numFeaturesToLoad);
    MEMBER(Preferences, applicationId);
    MEMBER(Preferences, engine);
    MEMBER(Preferences, engineVersion);
    MEMBER(Preferences, projectId);
    MEMBER(Preferences, renderAPI);

    SL_TYPE(ViewportHandle);
    MEMBER(ViewportHandle, value);

    SL_TYPE(FeatureRequirements);
    MEMBER(FeatureRequirements, flags);
    MEMBER(FeatureRequirements, maxNumCPUThreads);
    MEMBER(FeatureRequirements, maxNumViewports);
    MEMBER(FeatureRequirements, numRequiredTags);
    MEMBER(FeatureRequirements, requiredTags);
    MEMBER(FeatureRequirements, osVersionDetected);
    MEMBER(FeatureRequirements, osVersionRequired);
    MEMBER(FeatureRequirements, driverVersionDetected);
    MEMBER(FeatureRequirements, driverVersionRequired);
    MEMBER(FeatureRequirements, vkNumComputeQueuesRequired);
    MEMBER(FeatureRequirements, vkNumGraphicsQueuesRequired);
    MEMBER(FeatureRequirements, vkNumDeviceExtensions);
    MEMBER(FeatureRequirements, vkDeviceExtensions);
    MEMBER(FeatureRequirements, vkNumInstanceExtensions);
    MEMBER(FeatureRequirements, vkInstanceExtensions);
    MEMBER(FeatureRequirements, vkNumFeatures12);
    MEMBER(FeatureRequirements, vkFeatures12);
    MEMBER(FeatureRequirements, vkNumFeatures13);
    MEMBER(FeatureRequirements, vkFeatures13);
    MEMBER(FeatureRequirements, vkNumOpticalFlowQueuesRequired);

    SL_TYPE(FeatureVersion);
    MEMBER(FeatureVersion, versionSL);
    MEMBER(FeatureVersion, versionNGX);

    SL_TYPE(AdapterInfo);
    MEMBER(AdapterInfo, deviceLUID);
    MEMBER(AdapterInfo, deviceLUIDSizeInBytes);
    MEMBER(AdapterInfo, vkPhysicalDevice);

    SL_TYPE(Constants);
    MEMBER(Constants, cameraViewToClip);
    MEMBER(Constants, clipToCameraView);
    MEMBER(Constants, clipToLensClip);
    MEMBER(Constants, clipToPrevClip);
    MEMBER(Constants, prevClipToClip);
    MEMBER(Constants, jitterOffset);
    MEMBER(Constants, mvecScale);
    MEMBER(Constants, cameraPinholeOffset);
    MEMBER(Constants, cameraPos);
    MEMBER(Constants, cameraUp);
    MEMBER(Constants, cameraRight);
    MEMBER(Constants, cameraFwd);
    MEMBER(Constants, cameraNear);
    MEMBER(Constants, cameraFar);
    MEMBER(Constants, cameraFOV);
    MEMBER(Constants, cameraAspectRatio);
    MEMBER(Constants, motionVectorsInvalidValue);
    MEMBER(Constants, depthInverted);
    MEMBER(Constants, cameraMotionIncluded);
    MEMBER(Constants, motionVectors3D);
    MEMBER(Constants, reset);
    MEMBER(Constants, orthographicProjection);
    MEMBER(Constants, motionVectorsDilated);
    MEMBER(Constants, motionVectorsJittered);
    MEMBER(Constants, minRelativeLinearDepthObjectSeparation);

    SL_TYPE(DLSSGOptions);
    MEMBER(DLSSGOptions, mode);
    MEMBER(DLSSGOptions, numFramesToGenerate);
    MEMBER(DLSSGOptions, flags);
    MEMBER(DLSSGOptions, dynamicResWidth);
    MEMBER(DLSSGOptions, dynamicResHeight);
    MEMBER(DLSSGOptions, numBackBuffers);
    MEMBER(DLSSGOptions, mvecDepthWidth);
    MEMBER(DLSSGOptions, mvecDepthHeight);
    MEMBER(DLSSGOptions, colorWidth);
    MEMBER(DLSSGOptions, colorHeight);
    MEMBER(DLSSGOptions, colorBufferFormat);
    MEMBER(DLSSGOptions, mvecBufferFormat);
    MEMBER(DLSSGOptions, depthBufferFormat);
    MEMBER(DLSSGOptions, hudLessBufferFormat);
    MEMBER(DLSSGOptions, uiBufferFormat);
    MEMBER(DLSSGOptions, onErrorCallback);
    MEMBER(DLSSGOptions, bReserved15);
    MEMBER(DLSSGOptions, queueParallelismMode);
    MEMBER(DLSSGOptions, enableUserInterfaceRecomposition);
    MEMBER(DLSSGOptions, dynamicTargetFrameRate);

    SL_TYPE(DLSSGState);
    MEMBER(DLSSGState, estimatedVRAMUsageInBytes);
    MEMBER(DLSSGState, status);
    MEMBER(DLSSGState, minWidthOrHeight);
    MEMBER(DLSSGState, numFramesActuallyPresented);
    MEMBER(DLSSGState, numFramesToGenerateMax);
    MEMBER(DLSSGState, bReserved4);
    MEMBER(DLSSGState, bIsVsyncSupportAvailable);
    MEMBER(DLSSGState, inputsProcessingCompletionFence);
    MEMBER(DLSSGState, lastPresentInputsProcessingCompletionFenceValue);
    MEMBER(DLSSGState, bIsDynamicMFGSupported);

    SL_TYPE(ReflexOptions);
    MEMBER(ReflexOptions, mode);
    MEMBER(ReflexOptions, frameLimitUs);
    MEMBER(ReflexOptions, useMarkersToOptimize);
    MEMBER(ReflexOptions, virtualKey);
    MEMBER(ReflexOptions, idThread);

    SL_TYPE(ReflexReport);
    MEMBER(ReflexReport, frameID);
    MEMBER(ReflexReport, inputSampleTime);
    MEMBER(ReflexReport, simStartTime);
    MEMBER(ReflexReport, simEndTime);
    MEMBER(ReflexReport, renderSubmitStartTime);
    MEMBER(ReflexReport, renderSubmitEndTime);
    MEMBER(ReflexReport, presentStartTime);
    MEMBER(ReflexReport, presentEndTime);
    MEMBER(ReflexReport, driverStartTime);
    MEMBER(ReflexReport, driverEndTime);
    MEMBER(ReflexReport, osRenderQueueStartTime);
    MEMBER(ReflexReport, osRenderQueueEndTime);
    MEMBER(ReflexReport, gpuRenderStartTime);
    MEMBER(ReflexReport, gpuRenderEndTime);
    MEMBER(ReflexReport, gpuActiveRenderTimeUs);
    MEMBER(ReflexReport, gpuFrameTimeUs);

    SL_TYPE(ReflexReport2);
    MEMBER(ReflexReport2, cameraConstructedTime);
    MEMBER(ReflexReport2, crossAdapterCopyTimeUs);

    SL_TYPE(ReflexState);
    MEMBER(ReflexState, lowLatencyAvailable);
    MEMBER(ReflexState, latencyReportAvailable);
    MEMBER(ReflexState, statsWindowMessage);
    MEMBER(ReflexState, frameReport);
    MEMBER(ReflexState, flashIndicatorDriverControlled);
    // ReflexReport2 tail padding makes these bytes meaningless.
    MEMBER_NO_DEFAULT(ReflexState, frameReport2);

    SL_TYPE(PCLOptions);
    MEMBER(PCLOptions, virtualKey);
    MEMBER(PCLOptions, idThread);

    SL_TYPE(PCLState);
    MEMBER(PCLState, statsWindowMessage);

    printf("LAYOUT kSDKVersion 0x%llx\n", static_cast<unsigned long long>(kSDKVersion));
}

int main()
{
    ngx();
    streamline();
    return 0;
}
