/*
 * A library with the functions of AMD's, made from AMD's own header, to check
 * the positions and types in src/adlx.rs against what a C compiler makes of
 * the header. Every function of an interface that this app does not use
 * counts a wrong call.
 *
 * AMD's header (MIT licence) is not in this repository:
 * https://github.com/GPUOpen-LibrariesAndSDKs/ADLX, folder SDK/Include.
 *
 *   gcc -shared -O1 -I <SDK/Include> -o adlx_fake.dll fake.c
 *   GPUTUNER_ADLX_FAKE=<absolute path of adlx_fake.dll> \
 *     cargo test -p gt-gpu-amd --lib -- --ignored made_from_amds_header
 */
#include "ADLX.h"
#include "ISystem2.h"
#include "IPerformanceMonitoring3.h"

#define EXPORT __declspec(dllexport)

static int wrong, references, ended;

EXPORT int fake_wrong_calls(void) { return wrong; }
EXPORT int fake_references(void) { return references; }
EXPORT int fake_ended(void) { return ended; }

static ADLX_RESULT ADLX_STD_CALL not_used(void) { wrong++; return ADLX_FAIL; }

/* Every interface here is one object that is never freed. */
static adlx_long ADLX_STD_CALL give_back(void *self) { (void)self; references--; return 0; }
static ADLX_RESULT give(void **out, void *object) { references++; *out = object; return ADLX_OK; }

static IADLXSystemVtbl system_table;
static IADLXGPUListVtbl list_table;
static IADLXGPUVtbl gpu_table;
static IADLXGPU2Vtbl gpu2_table;
static IADLXPerformanceMonitoringServicesVtbl monitoring_table;
static IADLXGPUMetricsSupportVtbl support_table;
static IADLXGPUMetricsSupport1Vtbl support1_table;
static IADLXGPUMetricsSupport3Vtbl support3_table;
static IADLXGPUMetricsVtbl metrics_table;
static IADLXGPUMetrics1Vtbl metrics1_table;
static IADLXGPUMetrics3Vtbl metrics3_table;

static IADLXSystem the_system = { &system_table };
static IADLXGPUList the_list = { &list_table };
static IADLXGPU the_gpu = { &gpu_table };
static IADLXGPU2 the_gpu2 = { &gpu2_table };
static IADLXPerformanceMonitoringServices the_monitoring = { &monitoring_table };
static IADLXGPUMetricsSupport the_support = { &support_table };
static IADLXGPUMetricsSupport1 the_support1 = { &support1_table };
static IADLXGPUMetricsSupport3 the_support3 = { &support3_table };
static IADLXGPUMetrics the_metrics = { &metrics_table };
static IADLXGPUMetrics1 the_metrics1 = { &metrics1_table };
static IADLXGPUMetrics3 the_metrics3 = { &metrics3_table };

static ADLX_RESULT ADLX_STD_CALL get_gpus(IADLXSystem *self, IADLXGPUList **out)
{ (void)self; return give((void **)out, &the_list); }
static ADLX_RESULT ADLX_STD_CALL get_monitoring(IADLXSystem *self, IADLXPerformanceMonitoringServices **out)
{ (void)self; return give((void **)out, &the_monitoring); }
static adlx_uint ADLX_STD_CALL list_size(IADLXGPUList *self) { (void)self; return 1; }
static ADLX_RESULT ADLX_STD_CALL list_at(IADLXGPUList *self, const adlx_uint at, IADLXGPU **out)
{ (void)self; return at == 0 ? give((void **)out, &the_gpu) : ADLX_INVALID_ARGS; }

static ADLX_RESULT ADLX_STD_CALL gpu_query(IADLXGPU *self, const wchar_t *id, void **out)
{ (void)self; return ADLX_IS_IID(id, IID_IADLXGPU2()) ? give(out, &the_gpu2) : ADLX_UNKNOWN_INTERFACE; }
static ADLX_RESULT ADLX_STD_CALL gpu_type(IADLXGPU2 *self, ADLX_GPU_TYPE *type)
{ (void)self; *type = GPUTYPE_DISCRETE; return ADLX_OK; }
static ADLX_RESULT ADLX_STD_CALL gpu_luid(IADLXGPU2 *self, ADLX_LUID *luid)
{ (void)self; luid->lowPart = 0x12345678; luid->highPart = -2; return ADLX_OK; }

static ADLX_RESULT ADLX_STD_CALL get_support(IADLXPerformanceMonitoringServices *self, IADLXGPU *gpu,
                                             IADLXGPUMetricsSupport **out)
{ (void)self; if ((void *)gpu != &the_gpu2) wrong++; return give((void **)out, &the_support); }
static ADLX_RESULT ADLX_STD_CALL get_current(IADLXPerformanceMonitoringServices *self, IADLXGPU *gpu,
                                             IADLXGPUMetrics **out)
{ (void)self; if ((void *)gpu != &the_gpu2) wrong++; return give((void **)out, &the_metrics); }

static ADLX_RESULT ADLX_STD_CALL support_query(IADLXGPUMetricsSupport *self, const wchar_t *id, void **out)
{
    (void)self;
    if (ADLX_IS_IID(id, IID_IADLXGPUMetricsSupport1())) return give(out, &the_support1);
    if (ADLX_IS_IID(id, IID_IADLXGPUMetricsSupport3())) return give(out, &the_support3);
    return ADLX_UNKNOWN_INTERFACE;
}
static ADLX_RESULT ADLX_STD_CALL metrics_query(IADLXGPUMetrics *self, const wchar_t *id, void **out)
{
    (void)self;
    if (ADLX_IS_IID(id, IID_IADLXGPUMetrics1())) return give(out, &the_metrics1);
    if (ADLX_IS_IID(id, IID_IADLXGPUMetrics3())) return give(out, &the_metrics3);
    return ADLX_UNKNOWN_INTERFACE;
}

static ADLX_RESULT yes(adlx_bool *out) { *out = true; return ADLX_OK; }
static ADLX_RESULT ADLX_STD_CALL supported(IADLXGPUMetricsSupport *self, adlx_bool *out)
{ (void)self; return yes(out); }
static ADLX_RESULT ADLX_STD_CALL supported1(IADLXGPUMetricsSupport1 *self, adlx_bool *out)
{ (void)self; return yes(out); }
static ADLX_RESULT ADLX_STD_CALL supported3(IADLXGPUMetricsSupport3 *self, adlx_bool *out)
{ (void)self; return yes(out); }

#define READS(name, interface, type, value) \
    static ADLX_RESULT ADLX_STD_CALL name(interface *self, type *out) \
    { (void)self; *out = value; return ADLX_OK; }
READS(usage, IADLXGPUMetrics, adlx_double, 12.5)
READS(clock_speed, IADLXGPUMetrics, adlx_int, 2505)
READS(memory_clock, IADLXGPUMetrics, adlx_int, 1250)
READS(temperature, IADLXGPUMetrics, adlx_double, 55.5)
READS(hotspot, IADLXGPUMetrics, adlx_double, 70.25)
READS(chip_power, IADLXGPUMetrics, adlx_double, 210.5)
READS(board_power, IADLXGPUMetrics, adlx_double, 260.75)
READS(fan_speed, IADLXGPUMetrics, adlx_int, 1400)
READS(voltage, IADLXGPUMetrics, adlx_int, 1050)
READS(memory_temperature, IADLXGPUMetrics1, adlx_double, 80.5)
READS(fan_duty, IADLXGPUMetrics3, adlx_int, 37)

/* Fills a table with the function that counts, then the ones in use. */
static void fill(void *table, size_t size)
{
    size_t entry;
    for (entry = 0; entry < size / sizeof(void *); entry++) ((void **)table)[entry] = (void *)not_used;
}
#define FILL(table) fill(&table, sizeof table)
#define COUNTED(table) FILL(table); table.Release = (void *)give_back

EXPORT ADLX_RESULT ADLX_CDECL_CALL ADLXInitialize(adlx_uint64 version, IADLXSystem **out)
{
    if (version != ADLX_FULL_VERSION) return ADLX_BAD_VER;
    FILL(system_table);
    system_table.GetGPUs = get_gpus;
    system_table.GetPerformanceMonitoringServices = get_monitoring;
    COUNTED(list_table);
    list_table.Size = list_size;
    list_table.At_GPUList = list_at;
    COUNTED(gpu_table);
    gpu_table.QueryInterface = gpu_query;
    COUNTED(gpu2_table);
    gpu2_table.Type = gpu_type;
    gpu2_table.LUID = gpu_luid;
    COUNTED(monitoring_table);
    monitoring_table.GetSupportedGPUMetrics = get_support;
    monitoring_table.GetCurrentGPUMetrics = get_current;
    COUNTED(support_table);
    support_table.QueryInterface = support_query;
    support_table.IsSupportedGPUUsage = supported;
    support_table.IsSupportedGPUClockSpeed = supported;
    support_table.IsSupportedGPUVRAMClockSpeed = supported;
    support_table.IsSupportedGPUTemperature = supported;
    support_table.IsSupportedGPUHotspotTemperature = supported;
    support_table.IsSupportedGPUPower = supported;
    support_table.IsSupportedGPUTotalBoardPower = supported;
    support_table.IsSupportedGPUFanSpeed = supported;
    support_table.IsSupportedGPUVoltage = supported;
    COUNTED(support1_table);
    support1_table.IsSupportedGPUMemoryTemperature = supported1;
    COUNTED(support3_table);
    support3_table.IsSupportedGPUFanDuty = supported3;
    COUNTED(metrics_table);
    metrics_table.QueryInterface = metrics_query;
    metrics_table.GPUUsage = usage;
    metrics_table.GPUClockSpeed = clock_speed;
    metrics_table.GPUVRAMClockSpeed = memory_clock;
    metrics_table.GPUTemperature = temperature;
    metrics_table.GPUHotspotTemperature = hotspot;
    metrics_table.GPUPower = chip_power;
    metrics_table.GPUTotalBoardPower = board_power;
    metrics_table.GPUFanSpeed = fan_speed;
    metrics_table.GPUVoltage = voltage;
    COUNTED(metrics1_table);
    metrics1_table.GPUMemoryTemperature = memory_temperature;
    COUNTED(metrics3_table);
    metrics3_table.GPUFanDuty = fan_duty;
    *out = &the_system;
    return ADLX_OK;
}

EXPORT ADLX_RESULT ADLX_CDECL_CALL ADLXQueryVersion(const char **version) { *version = "9.8"; return ADLX_OK; }
EXPORT ADLX_RESULT ADLX_CDECL_CALL ADLXTerminate(void) { ended++; return ADLX_OK; }
