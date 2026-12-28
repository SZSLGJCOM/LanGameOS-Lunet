// Optional Android arm64 backend. Only the component worker calls these methods.
// Arm libGPUCounters 2.5.0. No changes to clock policy, Android permissions or the renderer.
#include <jni.h>
#include <hwcpipe/gpu.hpp>
#include <hwcpipe/sampler.hpp>
#include <device/hwcnt/sample.hpp>
#include <cmath>
#include <cstdint>
#include <memory>

namespace {
namespace hw = hwcpipe::device::hwcnt;

struct Window {
    uint64_t elapsed_ns;
    uint64_t cycles;
};

// The public sampler exposes active cycles, but not the matching time range. Its backend
// policy lets us take metadata from the very same read, before the sample is released.
thread_local Window window{};
class TimedSample final : public hw::sample {
public:
    TimedSample(hw::reader& reader, std::error_code& error) : hw::sample(reader, error) {
        if (error) return;
        const auto& m = get_metadata();
        if (m.flags.error || m.flags.stretched || m.timestamp_ns_end <= m.timestamp_ns_begin) return;
        window.elapsed_ns = m.timestamp_ns_end - m.timestamp_ns_begin;
        // Reading gpu_cycle without this feature is undefined. Some G710 kernels omit it.
        if (reader.get_features().has_gpu_cycle) window.cycles = m.gpu_cycle;
    }
};

struct Policy : hwcpipe::detail::hwcpipe_backend_policy {
    using sample_type = TimedSample;
};
using Sampler = hwcpipe::sampler<Policy>;
} // namespace

extern "C" JNIEXPORT jlong JNICALL
Java_com_langame_lunet_ArmCountersNative_open(JNIEnv*, jclass) {
    hwcpipe::gpu gpu(0);
    if (!gpu) return 0;
    hwcpipe::sampler_config config(gpu);
    if (config.add_counter(MaliGPUActiveCy)) return 0;
    auto sampler = std::make_unique<Sampler>(config);
    if (!*sampler || sampler->start_sampling()) return 0;
    return reinterpret_cast<jlong>(sampler.release());
}

extern "C" JNIEXPORT jlongArray JNICALL
Java_com_langame_lunet_ArmCountersNative_read(JNIEnv* env, jclass, jlong handle) {
    auto* sampler = reinterpret_cast<Sampler*>(handle);
    window = {};
    if (!sampler || sampler->sample_now() || !window.elapsed_ns) return nullptr;
    hwcpipe::counter_sample sample{};
    if (sampler->get_counter_value(MaliGPUActiveCy, sample)) return nullptr;
    const double active = sample.type == hwcpipe::counter_sample::type::uint64
        ? static_cast<double>(sample.value.uint64) : sample.value.float64;
    if (!std::isfinite(active) || active < 0 || active >= 0x1p63) return nullptr;
    const jlong values[]{static_cast<jlong>(active), static_cast<jlong>(window.elapsed_ns),
                         static_cast<jlong>(window.cycles)};
    auto array = env->NewLongArray(3);
    if (array) env->SetLongArrayRegion(array, 0, 3, values);
    return array;
}

extern "C" JNIEXPORT void JNICALL
Java_com_langame_lunet_ArmCountersNative_close(JNIEnv*, jclass, jlong handle) {
    std::unique_ptr<Sampler> sampler(reinterpret_cast<Sampler*>(handle));
    if (sampler) (void)sampler->stop_sampling();
}
