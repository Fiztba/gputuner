using System.Text.Json;
using System.Text.Json.Nodes;
using Xunit;

namespace GpuTuner.Ipc.Tests;

public sealed class SchemaRoundTripTests
{
    /// <summary>Every schema file name mapped to the DTO it must round-trip through.</summary>
    private static readonly Dictionary<string, Type> Map = new()
    {
        ["error.response.json"] = typeof(Response<EmptyParams>),
        ["error.busy.response.json"] = typeof(Response<EmptyParams>),
        ["error.starting.response.json"] = typeof(Response<EmptyParams>),
        ["error.service_not_elevated.response.json"] = typeof(Response<EmptyParams>),
        ["hello.request.json"] = typeof(Request<HelloParams>),
        ["hello.response.json"] = typeof(Response<HelloResult>),
        ["get_system.request.json"] = typeof(Request<EmptyParams>),
        ["get_system.response.json"] = typeof(Response<SystemInfo>),
        ["get_baseline.request.json"] = typeof(Request<GetBaselineParams>),
        ["get_baseline.response.json"] = typeof(Response<GetBaselineResult>),
        ["get_telemetry.request.json"] = typeof(Request<GetTelemetryParams>),
        ["get_telemetry.response.json"] = typeof(Response<GetTelemetryResult>),
        ["get_history.request.json"] = typeof(Request<GetHistoryParams>),
        ["get_history.response.json"] = typeof(Response<GetHistoryResult>),
        ["subscribe.request.json"] = typeof(Request<SubscribeParams>),
        ["subscribe.response.json"] = typeof(Response<SubscribeResult>),
        ["unsubscribe.request.json"] = typeof(Request<EmptyParams>),
        ["unsubscribe.response.json"] = typeof(Response<UnsubscribeResult>),
        ["get_report.request.json"] = typeof(Request<EmptyParams>),
        ["get_report.response.json"] = typeof(Response<GetReportResult>),
        ["get_system_history.request.json"] = typeof(Request<GetSystemHistoryParams>),
        ["get_system_history.response.json"] = typeof(Response<GetSystemHistoryResult>),
        ["get_settings.request.json"] = typeof(Request<EmptyParams>),
        ["get_settings.response.json"] = typeof(Response<GetSettingsResult>),
        ["set_adapter_rating.request.json"] = typeof(Request<SetAdapterRatingParams>),
        ["set_adapter_rating.response.json"] = typeof(Response<SetAdapterRatingResult>),
        ["telemetry.event.json"] = typeof(EventMessage<TelemetryEvent>),
        ["system_telemetry.event.json"] = typeof(EventMessage<SystemTelemetryEvent>),
        ["error.out_of_range.response.json"] = typeof(Response<EmptyParams>),
        ["error.not_available.response.json"] = typeof(Response<EmptyParams>),
        ["error.readback_mismatch.response.json"] = typeof(Response<EmptyParams>),
        ["error.gpu_mismatch.response.json"] = typeof(Response<EmptyParams>),
        ["get_controls.request.json"] = typeof(Request<GetControlsParams>),
        ["get_controls.response.json"] = typeof(Response<GetControlsResult>),
        ["get_tuning_state.request.json"] = typeof(Request<GetTuningStateParams>),
        ["get_tuning_state.response.json"] = typeof(Response<GetTuningStateResult>),
        ["apply.request.json"] = typeof(Request<ApplyParams>),
        ["apply.response.json"] = typeof(Response<ApplyResult>),
        ["revert.request.json"] = typeof(Request<RevertParams>),
        ["revert.response.json"] = typeof(Response<RevertResult>),
        ["tuning.event.json"] = typeof(EventMessage<TuningEvent>),
        ["error.not_found.response.json"] = typeof(Response<EmptyParams>),
        ["list_profiles.request.json"] = typeof(Request<EmptyParams>),
        ["list_profiles.response.json"] = typeof(Response<ListProfilesResult>),
        ["put_profile.request.json"] = typeof(Request<PutProfileParams>),
        ["put_profile.response.json"] = typeof(Response<PutProfileResult>),
        ["delete_profile.request.json"] = typeof(Request<DeleteProfileParams>),
        ["delete_profile.response.json"] = typeof(Response<DeleteProfileResult>),
        // The apply method with a profile id in place of values: the same types as apply.
        ["apply_profile.request.json"] = typeof(Request<ApplyParams>),
        ["apply_profile.response.json"] = typeof(Response<ApplyResult>),
        ["keep.request.json"] = typeof(Request<KeepParams>),
        ["keep.response.json"] = typeof(Response<KeepResult>),
        ["profiles.event.json"] = typeof(EventMessage<ProfilesEvent>),
        ["get_power_policies.request.json"] = typeof(Request<GetPowerPoliciesParams>),
        ["get_power_policies.response.json"] = typeof(Response<GetPowerPoliciesResult>),
        ["get_override.request.json"] = typeof(Request<GetOverrideParams>),
        ["get_override.response.json"] = typeof(Response<GetOverrideResult>),
        ["put_firmware_image.request.json"] = typeof(Request<PutFirmwareImageParams>),
        ["put_firmware_image.response.json"] = typeof(Response<PutFirmwareImageResult>),
        ["read_firmware_image.request.json"] = typeof(Request<ReadFirmwareImageParams>),
        ["read_firmware_image.response.json"] = typeof(Response<ReadFirmwareImageResult>),
        ["plan_override.request.json"] = typeof(Request<PlanOverrideParams>),
        ["plan_override.response.json"] = typeof(Response<PlanOverrideResult>),
        ["apply_override.request.json"] = typeof(Request<ApplyOverrideParams>),
        ["apply_override.response.json"] = typeof(Response<ApplyOverrideResult>),
        ["remove_override.request.json"] = typeof(Request<RemoveOverrideParams>),
        ["remove_override.response.json"] = typeof(Response<RemoveOverrideResult>),
        ["override.event.json"] = typeof(EventMessage<OverrideEvent>),
        // The same event inside the two minutes after a reload: Keep possible in 115 s.
        ["override_reload_guard.event.json"] = typeof(EventMessage<OverrideEvent>),
        ["remove_foreign_override.request.json"] = typeof(Request<RemoveForeignOverrideParams>),
        ["remove_foreign_override.response.json"] = typeof(Response<RemoveForeignOverrideResult>),
        ["reload_driver.request.json"] = typeof(Request<ReloadDriverParams>),
        ["reload_driver.response.json"] = typeof(Response<ReloadDriverResult>),
        ["get_cpu_cap.request.json"] = typeof(Request<EmptyParams>),
        ["get_cpu_cap.response.json"] = typeof(Response<CpuCapResult>),
        ["set_cpu_cap.request.json"] = typeof(Request<SetCpuCapParams>),
        ["set_cpu_cap.response.json"] = typeof(Response<CpuCapResult>),
        ["clear_cpu_cap.request.json"] = typeof(Request<EmptyParams>),
        ["clear_cpu_cap.response.json"] = typeof(Response<CpuCapResult>),
        ["cpu_cap.event.json"] = typeof(EventMessage<CpuCapEvent>),
        // The same method with a limit for each group of cores.
        ["set_cpu_limits.request.json"] = typeof(Request<SetCpuLimitsParams>),
        ["set_cpu_limits.response.json"] = typeof(Response<CpuCapResult>),
        // The same answer while the battery guard holds two groups.
        ["get_cpu_cap_held.response.json"] = typeof(Response<CpuCapResult>),
        ["get_budget.request.json"] = typeof(Request<EmptyParams>),
        ["get_budget.response.json"] = typeof(Response<BudgetResult>),
        // The same answer in the guard's other states.
        ["get_budget_stepping_down.response.json"] = typeof(Response<BudgetResult>),
        ["get_budget_holding.response.json"] = typeof(Response<BudgetResult>),
        ["get_budget_rising.response.json"] = typeof(Response<BudgetResult>),
        ["get_budget_cannot_watch.response.json"] = typeof(Response<BudgetResult>),
        ["get_budget_drain.response.json"] = typeof(Response<BudgetResult>),
        ["start_calibration.request.json"] = typeof(Request<StartCalibrationParams>),
        ["start_calibration.response.json"] = typeof(Response<BudgetResult>),
        ["cancel_calibration.request.json"] = typeof(Request<EmptyParams>),
        ["cancel_calibration.response.json"] = typeof(Response<BudgetResult>),
        ["set_system_reserve.request.json"] = typeof(Request<SetSystemReserveParams>),
        ["set_system_reserve.response.json"] = typeof(Response<BudgetResult>),
        ["budget.event.json"] = typeof(EventMessage<BudgetEvent>),
        ["set_budget_enabled.request.json"] = typeof(Request<SetBudgetEnabledParams>),
        ["set_budget_enabled.response.json"] = typeof(Response<BudgetResult>),
        ["set_total_draw_limit.request.json"] = typeof(Request<SetTotalDrawLimitParams>),
        ["set_total_draw_limit.response.json"] = typeof(Response<BudgetResult>),
        ["keep_override.request.json"] = typeof(Request<KeepOverrideParams>),
        ["keep_override.response.json"] = typeof(Response<KeepOverrideResult>),
        // The fans: an apply and a profile that carry a fan setting, and the control with its fans' part.
        ["apply_fans.request.json"] = typeof(Request<ApplyParams>),
        ["apply_fans.response.json"] = typeof(Response<ApplyResult>),
        ["get_controls_fans.response.json"] = typeof(Response<GetControlsResult>),
        ["put_profile_fans.request.json"] = typeof(Request<PutProfileParams>),
        // The V/F curve: an apply and a profile that carry offsets, and the control with its curve's part.
        ["apply_vf_curve.request.json"] = typeof(Request<ApplyParams>),
        ["apply_vf_curve.response.json"] = typeof(Response<ApplyResult>),
        ["get_controls_vf_curve.response.json"] = typeof(Response<GetControlsResult>),
        ["put_profile_vf_curve.request.json"] = typeof(Request<PutProfileParams>),
        // The same with a shape: asked as a shape, applied as the points written with that shape.
        ["apply_vf_curve_shape.request.json"] = typeof(Request<ApplyParams>),
        ["apply_vf_curve_shape.response.json"] = typeof(Response<ApplyResult>),
        ["get_controls_vf_curve_shape.response.json"] = typeof(Response<GetControlsResult>),
        ["put_profile_vf_curve_shape.request.json"] = typeof(Request<PutProfileParams>),
        // The tests of a tune.
        ["get_test.request.json"] = typeof(Request<EmptyParams>),
        ["get_test.response.json"] = typeof(Response<TestStateResult>),
        ["start_test.request.json"] = typeof(Request<StartTestParams>),
        ["start_test.response.json"] = typeof(Response<StartTestResult>),
        ["report_test.request.json"] = typeof(Request<ReportTestParams>),
        ["report_test.response.json"] = typeof(Response<ReportTestResult>),
        ["switch_test.request.json"] = typeof(Request<SwitchTestParams>),
        ["switch_test.response.json"] = typeof(Response<SwitchTestResult>),
        ["end_test_comparison.request.json"] = typeof(Request<EndTestParams>),
        ["end_test_comparison.response.json"] = typeof(Response<EndTestResult>),
        ["end_test.request.json"] = typeof(Request<EndTestParams>),
        ["end_test_memory.request.json"] = typeof(Request<EndTestParams>),
        ["end_test.response.json"] = typeof(Response<EndTestResult>),
        ["cancel_test.request.json"] = typeof(Request<EmptyParams>),
        ["cancel_test.response.json"] = typeof(Response<TestStateResult>),
        ["test.event.json"] = typeof(EventMessage<TestEvent>),
        // The auto-tuner's search.
        ["get_search.request.json"] = typeof(Request<EmptyParams>),
        ["get_search.response.json"] = typeof(Response<SearchStateResult>),
        ["get_search_left.response.json"] = typeof(Response<SearchStateResult>),
        ["get_search_stopped.response.json"] = typeof(Response<SearchStateResult>),
        ["get_search_quieter.response.json"] = typeof(Response<SearchStateResult>),
        ["start_search.request.json"] = typeof(Request<StartSearchParams>),
        ["start_search.response.json"] = typeof(Response<StartSearchResult>),
        ["next_search_step.request.json"] = typeof(Request<NextSearchStepParams>),
        ["next_search_step.response.json"] = typeof(Response<NextSearchStepResult>),
        ["next_search_step_done.response.json"] = typeof(Response<NextSearchStepResult>),
        ["cancel_search.request.json"] = typeof(Request<EmptyParams>),
        ["cancel_search.response.json"] = typeof(Response<SearchStateResult>),
        ["discard_search.request.json"] = typeof(Request<EmptyParams>),
        ["discard_search.response.json"] = typeof(Response<SearchStateResult>),
        ["search.event.json"] = typeof(EventMessage<SearchEvent>),
        ["search_fitting.event.json"] = typeof(EventMessage<SearchEvent>),
        ["search_memory.event.json"] = typeof(EventMessage<SearchEvent>),
        // Frame times: asked by the overlay and the command line, here so that both languages agree.
        ["get_frames.request.json"] = typeof(Request<GetFramesParams>),
        ["get_frames.response.json"] = typeof(Response<GetFramesResult>),
        ["get_trend.request.json"] = typeof(Request<GetTrendParams>),
        ["get_trend.response.json"] = typeof(Response<GetTrendResult>),
        ["list_profiles_tested.response.json"] = typeof(Response<ListProfilesResult>),
    };

    internal static string SchemaDirectory()
    {
        for (var dir = new DirectoryInfo(AppContext.BaseDirectory); dir is not null; dir = dir.Parent)
        {
            var candidate = Path.Combine(dir.FullName, "schemas");
            if (File.Exists(Path.Combine(candidate, "hello.request.json")))
            {
                return candidate;
            }
        }

        throw new DirectoryNotFoundException("Could not find the schemas folder above the test binaries.");
    }

    public static TheoryData<string> SchemaFiles()
    {
        var data = new TheoryData<string>();
        foreach (var path in Directory.GetFiles(SchemaDirectory(), "*.json").Order(StringComparer.Ordinal))
        {
            data.Add(Path.GetFileName(path));
        }

        return data;
    }

    [Fact]
    public void EverySchemaFileHasADto()
    {
        var onDisk = Directory.GetFiles(SchemaDirectory(), "*.json").Select(Path.GetFileName).ToHashSet();
        Assert.NotEmpty(onDisk);
        Assert.Empty(onDisk.Except(Map.Keys));
        Assert.Empty(Map.Keys.Except(onDisk));
    }

    [Theory]
    [InlineData("error.starting.response.json", ErrorCode.Starting, "starting")]
    [InlineData("error.busy.response.json", ErrorCode.Busy, "busy")]
    [InlineData("error.service_not_elevated.response.json", ErrorCode.ServiceNotElevated, "service_not_elevated")]
    [InlineData("error.response.json", ErrorCode.UnknownMethod, "unknown_method")]
    [InlineData("error.out_of_range.response.json", ErrorCode.OutOfRange, "out_of_range")]
    [InlineData("error.not_available.response.json", ErrorCode.NotAvailable, "not_available")]
    [InlineData("error.readback_mismatch.response.json", ErrorCode.ReadbackMismatch, "readback_mismatch")]
    [InlineData("error.gpu_mismatch.response.json", ErrorCode.GpuMismatch, "gpu_mismatch")]
    [InlineData("error.not_found.response.json", ErrorCode.NotFound, "not_found")]
    public void ErrorExamplesReadAsTheirOwnCode(string fileName, ErrorCode code, string wire)
    {
        var original = File.ReadAllText(Path.Combine(SchemaDirectory(), fileName));

        var response = JsonSerializer.Deserialize<Response<EmptyParams>>(original, JsonOptions.Wire)!;

        Assert.False(response.Ok);
        Assert.Null(response.Result);
        Assert.Equal(code, response.Error!.Code);
        Assert.False(string.IsNullOrWhiteSpace(response.Error.Message));
        Assert.Equal($"\"{wire}\"", JsonSerializer.Serialize(code, JsonOptions.Wire));
        Assert.Equal(code, JsonSerializer.Deserialize<ErrorCode>($"\"{wire}\"", JsonOptions.Wire));
    }

    [Theory]
    [MemberData(nameof(SchemaFiles))]
    public void RoundTripsToSemanticallyEqualJson(string fileName)
    {
        Assert.True(Map.TryGetValue(fileName, out var type), $"No DTO mapped for {fileName}.");
        var original = File.ReadAllText(Path.Combine(SchemaDirectory(), fileName));

        var dto = JsonSerializer.Deserialize(original, type!, JsonOptions.Wire);
        Assert.NotNull(dto);
        var written = JsonSerializer.Serialize(dto, type!, JsonOptions.Wire);

        var expected = JsonNode.Parse(original);
        var actual = JsonNode.Parse(written);
        Assert.True(
            JsonNode.DeepEquals(expected, actual),
            $"{fileName} changed in the round trip.\nExpected: {expected?.ToJsonString()}\nActual:   {written}");
    }
}
