using System.Text.Json;
using GpuTuner.App.ViewModels;
using GpuTuner.Ipc;
using Xunit;

namespace GpuTuner.App.Tests;

/// <summary>
/// The words of the "Beyond factory limits" page, pinned: a sentence for every status, and each
/// section as the wire examples give it.
/// </summary>
public sealed class OverrideTextTests
{
    private static T Result<T>(string method) =>
        FakeService.Example(method)["result"]!.Deserialize<T>(JsonOptions.Wire)!;

    private static OverrideState State(string method) => Result<GetOverrideResult>(method).State!;

    private static OverrideState WithStatus(OverrideStatus status, bool? proof = null, bool restartNeeded = true)
    {
        var state = State(Methods.ApplyOverride) with { Status = status };
        return proof is null ? state : state with { Own = state.Own! with { Proof = proof.Value, RestartNeeded = restartNeeded } };
    }

    public static TheoryData<OverrideStatus, bool?, bool, string> Sentences() => new()
    {
        { OverrideStatus.None, null, true, "GPUTuner has written no override on this GPU." },
        {
            OverrideStatus.Written, false, true,
            "Written: GPUTuner's values are in the driver's settings exactly as it wrote them, but nothing has " +
            "changed for the GPU yet: the driver reads them only when it loads. The driver has to load again for " +
            "them to take effect: reload it now with \"Reload the graphics driver now...\" below, or " +
            "restart Windows."
        },
        {
            OverrideStatus.Written, false, false,
            "Written: GPUTuner's values are in the driver's settings, and Windows has been restarted since. The " +
            "service checks what the driver reports a few minutes after it started, and removes the values by " +
            "itself if that is not exactly the planned change."
        },
        {
            OverrideStatus.RemovalPending, null, true,
            "Removal pending: GPUTuner has deleted its values, but the driver keeps the maximum it loaded until " +
            "it loads again. To be back at the factory values, reload it now with \"Reload the graphics driver " +
            "now...\" below, or restart Windows."
        },
        {
            OverrideStatus.OnTrial, false, false,
            "On trial: the check after the driver loaded passed, the driver reports exactly the raised maximum " +
            "and no other change. Keep it once you are satisfied with it, or remove it."
        },
        {
            OverrideStatus.OnTrial, true, false,
            "The proof passed: once the driver had loaded it, it reported exactly the planned change and no " +
            "other. The proof raises nothing and cannot be kept; it has done its work. Remove takes it back: the " +
            "driver lets go of it when it loads again, at once with a reload or at the next restart of Windows."
        },
        {
            OverrideStatus.Kept, false, false,
            "Kept: the raised maximum passed its check and was kept after its trial."
        },
        {
            OverrideStatus.Ineffective, null, true,
            "Ineffective: the service removed GPUTuner's values, because after the driver loaded them the maximum " +
            "they set did not move. The override does not work on this machine."
        },
        {
            OverrideStatus.Unexpected, null, true,
            "Unexpected: the service removed GPUTuner's values, because after the driver loaded them it reported " +
            "a change that was not planned. A restart of Windows brings the factory values back."
        },
        {
            OverrideStatus.RemovedAtStart, null, true,
            "Removed at start: the service removed GPUTuner's values when it started, because the first run of " +
            "Windows under them did not end in an orderly way, or the GPU was missing or reported a problem. A " +
            "restart of Windows brings the factory values back."
        },
        {
            OverrideStatus.IdentityChanged, null, true,
            "Identity changed: the service removed GPUTuner's values, because the GPU or its firmware version is " +
            "no longer the one they were written for. A restart of Windows brings the factory values back."
        },
        {
            OverrideStatus.RemovedInSafeMode, null, true,
            "Removed in Safe Mode: Windows was started in Safe Mode, where the NVIDIA driver is not loaded, and " +
            "the service removed GPUTuner's values there without being asked. The next normal start of Windows " +
            "is at the factory values."
        },
        {
            OverrideStatus.ReloadFailed, null, true,
            "Reload failed: the service restarted the display adapter to load or to unload GPUTuner's values, " +
            "and the adapter did not come back as it should. The service deleted its values and restarted the " +
            "adapter once more. If the screen or the GPU is still not as it was, restart Windows."
        },
        {
            OverrideStatus.RemovedExternally, null, true,
            // The example's values are GPUTuner's own: what is left of an override removed in part.
            "Partly removed by something else: some of the values GPUTuner wrote are gone from the driver's " +
            "settings, or somebody else changed them; the rest are still there exactly as GPUTuner wrote them. " +
            "Remove deletes those, and leaves alone what somebody else changed."
        },
        {
            OverrideStatus.Unknown, null, true,
            "Not known: the service cannot read its override journal, so it does not know what GPUTuner has " +
            "written. Nothing is written until that is sorted out."
        },
        {
            OverrideStatus.Other, null, true,
            "The service reports a state of the override that this version of the window does not know."
        },
    };

    [Theory]
    [MemberData(nameof(Sentences))]
    public void EveryStatusHasItsSentence(OverrideStatus status, bool? proof, bool restartNeeded, string expected) =>
        Assert.Equal(expected, OverrideViewModel.StatusText(WithStatus(status, proof, restartNeeded)));

    [Fact]
    public void WhileAReloadIsUnderWayTheStateSaysSoAndAdvisesNothing()
    {
        var written = WithStatus(OverrideStatus.Written, proof: false) with { ReloadBegunAtUnixS = 1763467204 };
        Assert.Equal(
            "Written: GPUTuner's values are in the driver's settings exactly as it wrote them, and the graphics " +
            "driver is being reloaded to load them.",
            OverrideViewModel.StatusText(written));
        Assert.Equal(
            "Removal pending: GPUTuner has deleted its values, and the graphics driver is being reloaded to let go " +
            "of them.",
            OverrideViewModel.StatusText(written with { Status = OverrideStatus.RemovalPending }));
        Assert.Equal(
            $"A reload of the graphics driver began {Format.LocalTime(1763467204)} and is under way: the display " +
            "adapter is being restarted. What came of it shows here once the driver has loaded again.",
            OverrideViewModel.ReloadUnderWayText(1763467204));
        // The state of the reload_driver example says so too.
        var example = Result<ReloadDriverResult>(Methods.ReloadDriver);
        Assert.Equal(ReloadAnswer.Restarting, example.Answer);
        Assert.StartsWith("Written: GPUTuner's values are in the driver's settings exactly as it wrote them, and the graphics",
            OverrideViewModel.StatusText(example.State!));
    }

    [Fact]
    public void EachEndingOfAReloadHasItsLineAndOnlyTheMeantOnesAreAsMeant()
    {
        OverrideState Of(OverrideStatus status, bool proof = false) => WithStatus(status, proof, restartNeeded: false);
        Assert.Equal(OverrideViewModel.Ending.ProofPassed, OverrideViewModel.EndingOf(Of(OverrideStatus.OnTrial, proof: true)));
        Assert.Equal(OverrideViewModel.Ending.InForce, OverrideViewModel.EndingOf(Of(OverrideStatus.OnTrial)));
        Assert.Equal(OverrideViewModel.Ending.InForce, OverrideViewModel.EndingOf(Of(OverrideStatus.Kept)));
        Assert.Equal(OverrideViewModel.Ending.Removed, OverrideViewModel.EndingOf(Of(OverrideStatus.None)));
        Assert.Equal(OverrideViewModel.Ending.StillWaiting, OverrideViewModel.EndingOf(Of(OverrideStatus.RemovalPending)));
        Assert.Equal(OverrideViewModel.Ending.Other, OverrideViewModel.EndingOf(Of(OverrideStatus.RemovedExternally)));
        Assert.True(OverrideViewModel.AsMeant(OverrideStatus.Written, OverrideViewModel.Ending.InForce));
        Assert.True(OverrideViewModel.AsMeant(OverrideStatus.Written, OverrideViewModel.Ending.ProofPassed));
        Assert.True(OverrideViewModel.AsMeant(OverrideStatus.RemovalPending, OverrideViewModel.Ending.Removed));
        Assert.False(OverrideViewModel.AsMeant(OverrideStatus.Written, OverrideViewModel.Ending.Removed));
        Assert.False(OverrideViewModel.AsMeant(OverrideStatus.RemovalPending, OverrideViewModel.Ending.StillWaiting));
        Assert.Equal(
            "What came of the reload: the proof passed. The driver loaded the value and reported exactly the planned " +
            "change, and nothing else moved.",
            OverrideViewModel.EndingLine(Of(OverrideStatus.OnTrial, proof: true)));
        Assert.Equal(
            "What came of the reload: the override is now removed by something else.",
            OverrideViewModel.EndingLine(Of(OverrideStatus.RemovedExternally)));
        Assert.Equal(
            "No end of the reload within 90 seconds: the connection to the service was lost, as it is once the " +
            "display adapter is back. The service goes on by itself; Read again shows what holds.",
            OverrideViewModel.TimedOutLine(OverrideViewModel.LostWhy));
    }

    [Fact]
    public void EveryStatusIsCovered()
    {
        var covered = Sentences().Select(row => (OverrideStatus)row[0]).ToHashSet();
        Assert.Equal(Enum.GetValues<OverrideStatus>().ToHashSet(), covered);
        // Each says something of its own.
        var texts = Sentences().Select(row => (string)row[3]).ToList();
        Assert.Equal(texts.Count, texts.Distinct().Count());
    }

    [Fact]
    public void TheApplyExampleSaysWhatWasWrittenAndThatTheDriverHasToLoadAgainBothWays()
    {
        var state = State(Methods.ApplyOverride);

        Assert.Equal(
            [
                $"What GPUTuner wrote, {Format.LocalTime(1763467200)}: the proof, which raises nothing.",
                "  romOverride00: total board power maximum, factory 140.0 W, new 139.0 W.",
            ],
            OverrideViewModel.WrittenLinesOf(state.Own));
        Assert.Contains(
            "The driver has to load again for them to take effect: reload it now with \"Reload the graphics " +
            "driver now...\" below, or restart Windows.",
            OverrideViewModel.StatusText(state));
        Assert.Equal(
            "The proof was written. Nothing changes for the GPU until the driver loads again: reload it with " +
            "\"Reload the graphics driver now...\", or restart Windows; the service then checks it.",
            OverrideViewModel.WrittenMessage(state));
        Assert.Equal(
            "Written to the driver's settings. Nothing changes for the GPU until the driver loads again: reload " +
            "it with \"Reload the graphics driver now...\", or restart Windows.",
            OverrideViewModel.WrittenMessage(state with { Own = state.Own! with { Proof = false } }));
        Assert.Equal(
            "romOverride00, GPUTuner's: sets the total board power maximum to 139.0 W (factory 140.0 W). " +
            "Bytes 950625004af4a3080004f81e0200.",
            OverrideViewModel.KeyLine(state.KeyValues![0], hasMap: true));
        Assert.Equal(
            "They are not in effect: the driver reports the factory values, because it has not loaded them " +
            "since they were written, or it passes them over.",
            OverrideViewModel.EffectText(state.Map, hasValues: true));
    }

    [Fact]
    public void TheKeepExampleSaysTheCheckAndTheProofInTheServicesSentences()
    {
        var state = State(Methods.KeepOverride);

        Assert.Equal(
            [
                $"Check after the driver loaded the values, {Format.LocalTime(1763557320)}: passed.",
                "  The check after the driver loaded passed: the maximum of policy 2 (total board power) reads " +
                "150.0 W, as written (140.0 W in the firmware); every other minimum, default and maximum of the 3 " +
                "policies reads as before, and no policy appeared or went.",
                $"Proof on this GPU model, firmware version and driver, {Format.LocalTime(1763470920)}: passed.",
                "  The check after the driver loaded passed: the maximum of policy 2 (total board power) reads " +
                "139.0 W, as written (140.0 W in the firmware).",
            ],
            OverrideViewModel.AfterLinesOf(state));
        Assert.Equal(
            "Kept: GPUTuner's override stays in place, and it is no longer on trial.",
            OverrideViewModel.KeptMessage(state));

        var failed = state with { Proof = state.Proof! with { Passed = false } };
        Assert.Contains(
            "failed. The override is unavailable on this machine, and nothing was ever raised here.",
            OverrideViewModel.AfterLinesOf(failed)[2]);
    }

    [Fact]
    public void TheGetOverrideExampleGivesTheImageTheFactoryValuesAndTheKey()
    {
        var state = State(Methods.GetOverride);

        var (rows, unconfirmed) = OverrideViewModel.FactoryRowsOf(state.Map!);
        Assert.Equal(
            [
                "Total board power: minimum 35.0 W, default 115.0 W, maximum 140.0 W (not confirmed by the driver).",
                "Board input current: minimum 1.0 A, default 9.8 A, maximum 9.8 A.",
                "Core rail: minimum 0.001 A, default 150.0 A, maximum 150.0 A.",
            ],
            rows);
        Assert.True(unconfirmed);
        Assert.Equal(
            "romOverride01, another program's: what it touches is not known without a map. Bytes 000000000041a408000498ab0200.",
            OverrideViewModel.KeyLine(state.KeyValues![1], hasMap: false));
        Assert.Equal(
            "romOverride01, another program's: in a form this version does not decode. Bytes 000000000041a408000498ab0200.",
            OverrideViewModel.KeyLine(state.KeyValues![1] with { Record = null }, hasMap: true));
        Assert.Equal(
            "SHA-256 5f2c1d0e9a8b7c6d5e4f3a2b1c0d9e8f7a6b5c4d3e2f1a0b9c8d7e6f5a4b3c2d, " +
            $"taken {Format.LocalTime(1762790400)}, held in memory only, not stored.",
            OverrideViewModel.ImageDetails(state.Image! with { Stored = false }));
        Assert.Equal(string.Empty, OverrideViewModel.EffectText(state.Map, hasValues: false));
        Assert.Equal(
            "Whether they are in effect cannot be told without a map.",
            OverrideViewModel.EffectText(null, hasValues: true));
    }

    [Fact]
    public void TheImagesLineIsOneOfFourAndAnUnknownSourceIsNotNamed()
    {
        var state = Result<GetOverrideResult>(Methods.GetOverride).State!;
        var none = state with { Image = null, Map = null, ImageRead = null };

        Assert.Equal(
            "Firmware image: read from the driver, 262148 bytes.",
            OverrideViewModel.ImageText(state with { Image = state.Image! with { Source = ImageSource.Driver } }, readPossible: true));
        Assert.Equal(
            "Firmware image: from a file, 262148 bytes.",
            OverrideViewModel.ImageText(state with { Image = state.Image! with { Source = ImageSource.File } }, readPossible: false));
        // An older service does not say: a file.
        Assert.Equal("Firmware image: from a file, 262148 bytes.", OverrideViewModel.ImageText(state, readPossible: false));
        Assert.Equal(
            "Firmware image: 262148 bytes.",
            OverrideViewModel.ImageText(state with { Image = state.Image! with { Source = ImageSource.Other } }, readPossible: true));
        Assert.Equal(
            "Firmware image: read from the driver when you raise a limit.",
            OverrideViewModel.ImageText(none with { ImageRead = new ImageReadState(true, null) }, readPossible: true));
        Assert.Equal(
            "Firmware image: needed as a file. The driver's settings hold override values.",
            OverrideViewModel.ImageText(
                none with { ImageRead = new ImageReadState(false, "the driver's settings hold override values") },
                readPossible: false));
        Assert.Equal("Firmware image: needed as a file.", OverrideViewModel.ImageText(none, readPossible: false));
        Assert.Equal(
            "Firmware image: needed as a file.",
            OverrideViewModel.ImageText(none with { ImageRead = new ImageReadState(false, " ") }, readPossible: false));
        Assert.Equal(
            "A firmware image file is a copy of the GPU's firmware, needed only when the driver does not hand the " +
            "image over; it must be this GPU's, of the firmware version the driver reports.",
            OverrideViewModel.ImageNote);
        Assert.Single(DesignRules.Sentences(OverrideViewModel.ImageNote));
    }

    [Fact]
    public void TheRemoveExamplesSayWhatHappenedAndWhatIsLeft()
    {
        var removed = Result<RemoveOverrideResult>(Methods.RemoveOverride);
        Assert.Equal(
            "Done: every value that was still as GPUTuner wrote it was deleted.",
            OverrideViewModel.RemovedMessage(removed.State, removed.Left!));

        var pending = removed.State! with { Status = OverrideStatus.RemovalPending };
        var left = State(Methods.GetOverride).KeyValues!.Take(1).ToList();
        Assert.Equal(
            "Done: every value that was still as GPUTuner wrote it was deleted. Left alone, because somebody " +
            "else changed them after GPUTuner wrote them: romOverride00. The driver keeps the values it loaded " +
            "until it loads again: reload it with \"Reload the graphics driver now...\", or restart Windows, to be " +
            "back at the factory values.",
            OverrideViewModel.RemovedMessage(pending, left));

        var foreign = Result<RemoveForeignOverrideResult>(Methods.RemoveForeignOverride);
        Assert.Equal(
            "Removed 2 values that GPUTuner did not write: romOverride00, romOverride01. They were saved first, " +
            "to saved-overrides-1763640000000.json in the service's data folder. The driver keeps what it loaded " +
            "from them until it loads again, and GPUTuner writes no override before that: reload it now with " +
            "\"Reload the graphics driver now...\", or restart Windows.",
            OverrideViewModel.ForeignRemovedMessage(foreign));
        // An override of GPUTuner's beside them, or an older service that does not say: a restart.
        const string restart = "Restart Windows now: the driver keeps what it loaded until then, and GPUTuner " +
                               "writes no override before that.";
        Assert.EndsWith(restart, OverrideViewModel.ForeignRemovedMessage(
            foreign with { State = foreign.State! with { Status = OverrideStatus.OnTrial, ForeignRemoved = null } }));
        Assert.EndsWith(restart, OverrideViewModel.ForeignRemovedMessage(foreign with { LoadNeeded = null }));
        Assert.EndsWith(
            "The driver reports the factory values of the firmware image, so it holds nothing of them: no reload " +
            "and no restart is needed.",
            OverrideViewModel.ForeignRemovedMessage(foreign with { LoadNeeded = false }));
        Assert.Equal(
            "Nothing was removed: the driver's settings hold no value that GPUTuner did not write.",
            OverrideViewModel.ForeignRemovedMessage(foreign with { Removed = [] }));
    }

    [Fact]
    public void APartlyRemovedOverrideAndAForeignRemovalAreSaidWithWhatRemoveAndReloadDo()
    {
        // Partly removed: what is left is GPUTuner's own, and Remove deletes it.
        var written = State(Methods.ApplyOverride);
        var partly = written with { Status = OverrideStatus.RemovedExternally, Own = null };
        Assert.Contains(partly.KeyValues!, v => v.Own);
        Assert.Equal(
            "Partly removed by something else: some of the values GPUTuner wrote are gone from the driver's " +
            "settings, or somebody else changed them; the rest are still there exactly as GPUTuner wrote them. " +
            "Remove deletes those, and leaves alone what somebody else changed.",
            OverrideViewModel.StatusText(partly));
        Assert.StartsWith("Removed by something else:", OverrideViewModel.StatusText(partly with { KeyValues = [] }));
        // What is left of the raise: its own title, and a third short line.
        var question = OverrideViewModel.RemoveQuestion(null, partly);
        Assert.Equal("Remove what is left of the raise?", question.Title);
        Assert.Equal(
            [
                "The maximums go back to factory; a limit above it is put back first.",
                "Reloading now blacks the screen for a few seconds, and a running game may close.",
                "Values another program changed are left alone.",
            ],
            question.Lines);
        Assert.Equal(("Remove and reload", "Remove at restart"), (question.GoLabel, question.OtherLabel));
        Assert.Equal("Remove the raise?", OverrideViewModel.RemoveQuestion(null, written).Title);
        Assert.Equal(2, OverrideViewModel.RemoveQuestion(null, written).Lines.Count);

        // A foreign removal pending: its own words, the reload offered for it, and its endings.
        var foreign = Result<RemoveForeignOverrideResult>(Methods.RemoveForeignOverride).State!;
        Assert.StartsWith("Removal pending: GPUTuner has deleted values another program wrote", OverrideViewModel.StatusText(foreign));
        Assert.Equal(
            ["It lets go of the values that were removed.", "The screen may go black for a few seconds, and a running game may close."],
            OverrideViewModel.ReloadQuestion(foreign, null).Lines);
        Assert.StartsWith(
            "The service then checks that the driver reports the factory values again.",
            OverrideViewModel.ReloadQuestion(foreign, null).Details);
        var back = foreign with
        {
            Status = OverrideStatus.None,
            ForeignRemoved = foreign.ForeignRemoved! with { LoadNeeded = false, AfterLoad = new ForeignAfterLoad(true, "back") },
        };
        Assert.True(OverrideViewModel.AsMeant(OverrideStatus.RemovalPending, OverrideViewModel.EndingOf(back)));
        Assert.Equal(
            "What came of the reload: the values another program wrote are removed, and the driver reports the " +
            "factory values of the firmware image again.",
            OverrideViewModel.EndingLine(back));
        var unchecked_ = back with { ForeignRemoved = back.ForeignRemoved! with { AfterLoad = new ForeignAfterLoad(false, "no image is held") } };
        Assert.Equal(
            "What came of the reload: the driver loaded again without the values another program wrote. Whether " +
            "it reports the factory values could not be checked: no image is held.",
            OverrideViewModel.EndingLine(unchecked_));
        Assert.Contains(OverrideViewModel.AfterLinesOf(back), line => line.StartsWith("Values another program wrote, removed "));
    }

    [Fact]
    public void TheSwitchsAnswerIsSaidAsTheServiceStoredIt()
    {
        var settings = Result<SetAllowUnvalidatedOverridesResult>(Methods.SetAllowUnvalidatedOverrides).Settings;
        Assert.Equal("Switched on for this machine.", OverrideViewModel.AllowOutcome(true, settings));
        Assert.Equal(
            "The service was asked to switch it off, but its settings say it is on.",
            OverrideViewModel.AllowOutcome(false, settings));
    }

    [Fact]
    public void ARefusalIsSaidInTheServicesSentenceAndNotPermittedAsNeedsAdministrator()
    {
        Assert.Equal(
            "Not written. No proof has passed on this GPU model.",
            OverrideViewModel.Refused(
                "Not written. ",
                new ServiceErrorException(Methods.ApplyOverride, ErrorCode.ProofNeeded, "no proof has passed on this GPU model")));
        Assert.Equal(
            "Needs administrator: This needs an elevated administrator.",
            OverrideViewModel.Refused(
                "Not written. ", new NotPermittedException(Methods.ApplyOverride, "this needs an elevated administrator")));
        Assert.Equal(
            "Not kept. The GPUTuner service is starting and still finding the hardware. Nothing was changed.",
            OverrideViewModel.Refused(
                "Not kept. ", new ServiceErrorException(Methods.KeepOverride, ErrorCode.Starting, "starting")));
    }
}
