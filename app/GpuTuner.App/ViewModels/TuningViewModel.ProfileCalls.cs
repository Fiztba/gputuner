using GpuTuner.Ipc;

namespace GpuTuner.App.ViewModels;

public sealed partial class TuningViewModel
{
    /// <summary>
    /// Asks the user the one question before a profile is deleted and returns the answer. The
    /// window sets it; with nobody to ask, or a question that cannot be shown, nothing is deleted.
    /// </summary>
    public Func<Question, Answer>? AskDelete { get; set; }

    /// <summary>
    /// Reads the stored profiles, the whole list or none of it. An older service and any
    /// refusal come back as an answer of their kind. What is about the whole connection is
    /// thrown, as <see cref="ReadAsync"/> throws it.
    /// </summary>
    internal static async Task<ProfilesLoad> ReadProfilesAsync(
        ServiceClient client, TimeSpan timeout, CancellationToken ct)
    {
        try
        {
            var result = await MainViewModel.WithTimeoutAsync(
                t => client.ListProfilesAsync(t), Methods.ListProfiles, timeout, ct);
            return ProfilesLoad.From(result.Profiles);
        }
        catch (OlderServiceException)
        {
            return ProfilesLoad.OlderService;
        }
        catch (ServiceErrorException ex) when (!MainViewModel.IsComeBackLater(ex))
        {
            return ProfilesLoad.Unreadable(Format.Sentence(ex.Message));
        }
        catch (ServiceDisconnectedException ex) when (IsUnreadableAnswer(ex, client))
        {
            return ProfilesLoad.Unreadable(UnreadableProfiles);
        }
    }

    /// <summary>
    /// Asks the service to store what the GPU would hold after Apply as a new profile for the
    /// selected GPU's model, under the name in the box: the temperature limit's slider as
    /// before, every limit this app has applied now, and every limit whose slider was moved
    /// (the moved value wins). The name goes out as typed; a name the service does not accept
    /// comes back with its sentence. Reports its outcome under the profiles; never throws.
    /// </summary>
    public async Task SaveProfileAsync()
    {
        if (!CanSaveProfile || _client is not { } client || _gpu is not { } gpu) return;
        var values = ProfileValues();
        if (LimitValues.IsEmpty(values)) return;
        var name = ProfileName;
        var draft = new ProfileDraft(Id: null, name, gpu, values, Automatic.None);
        var stored = false;
        var curve = CurveControl();
        await RunAsync(client, gpu, new CardCall(
            Methods.PutProfile,
            async (service, ct) =>
            {
                var result = await service.PutProfileAsync(draft, ct);
                stored = true;
                return new CallAnswer(ProfileSavedMessage(name, result, curve));
            },
            "Not saved. ", ProfilesNotPermitted,
            ProfileOutcomeUnknown("the profile was saved"), ProfileConnectionLost("the profile was saved")));

        // The name has been used. The box is free for the next one, unless one is being typed.
        if (stored && string.Equals(ProfileName, name, StringComparison.Ordinal)) ProfileName = string.Empty;
    }

    /// <summary>
    /// Asks the service to apply the stored profile <paramref name="id"/> on the selected GPU.
    /// The service validates, journals, writes and reads back as for any apply. Reports its
    /// outcome under the profiles; never throws.
    /// </summary>
    public Task ApplyProfileAsync(string id)
    {
        if (Row(id) is not { CanApply: true } row || _client is not { } client || _gpu is not { } gpu)
        {
            return Task.CompletedTask;
        }

        var name = row.Name;
        var kinds = KindsOf(row.Profile.Values);
        var curve = CurveControl();
        // One above the factory maximum that is not kept is refused in the service's words: it says
        // what it needs.
        var raised = row.Profile.State != ProfileState.Kept && Raised(row.Profile, Selected()) is not null;
        return RunAsync(client, gpu, new CardCall(
            Methods.Apply,
            async (service, ct) =>
            {
                var result = await service.ApplyProfileAsync(gpu, id, ct);
                return new CallAnswer(ProfileAppliedMessage(name, result, kinds, curve), result.State);
            },
            "Not applied. ", raised ? null : NotPermitted,
            ProfileOutcomeUnknown("the profile was applied"), ProfileConnectionLost("the profile was applied"))
        {
            ChangesTuning = true,
            Profile = id,
        });
    }

    /// <summary>
    /// Asks the service to mark the profile that is applied on the selected GPU as kept.
    /// <paramref name="id"/> is the row whose Keep was pressed; nothing is sent unless that
    /// profile is the one applied and it is on trial. Nothing is written to hardware.
    /// </summary>
    public Task KeepProfileAsync(string id)
    {
        if (Row(id) is not { CanKeep: true } row || _client is not { } client || _gpu is not { } gpu)
        {
            return Task.CompletedTask;
        }

        var name = row.Name;
        return RunAsync(client, gpu, new CardCall(
            Methods.Keep,
            async (service, ct) => new CallAnswer(ProfileKeptMessage(name, await service.KeepAsync(gpu, ct))),
            "Not kept. ", ProfilesNotPermitted,
            ProfileOutcomeUnknown("the profile was kept"), ProfileConnectionLost("the profile was kept"))
        {
            Profile = id,
        });
    }

    /// <summary>
    /// Asks the service to store the profile <paramref name="id"/> with a core clock 30 MHz lower.
    /// Its values are then other ones, so that it is untested and is applied by nothing but the user.
    /// </summary>
    public Task LowerProfileAsync(string id)
    {
        if (Row(id) is not { CanLower: true, ShowsLower: true } row || Lowered(row.Profile) is not { } lower
            || _client is not { } client || _gpu is not { } gpu)
        {
            return Task.CompletedTask;
        }

        var name = row.Name;
        var draft = new ProfileDraft(id, name, gpu, lower, Automatic.None);
        return RunAsync(client, gpu, new CardCall(
            Methods.PutProfile,
            async (service, ct) => new CallAnswer(ProfileLoweredMessage(name, await service.PutProfileAsync(draft, ct))),
            "Not changed. ", ProfilesNotPermitted,
            ProfileOutcomeUnknown("the profile was changed"), ProfileConnectionLost("the profile was changed"))
        {
            Profile = id,
        });
    }

    /// <summary>
    /// The values of <paramref name="profile"/> with a core clock 30 MHz lower; null for one that did
    /// not fail, that has no core clock of its own for the whole curve, or nothing left to lower.
    /// </summary>
    internal static TuningValues? Lowered(Profile profile) =>
        profile.State is ProfileState.Failed or ProfileState.Suspect
        && LimitValues.VfCurve(profile.Values)?.Shape is { OffsetKhz: > LowerByKhz } shape
            ? profile.Values with { VfCurve = VfSetting.OfShape(shape with { OffsetKhz = shape.OffsetKhz - LowerByKhz }) }
            : null;

    /// <summary>
    /// Asks once whether the profile <paramref name="id"/> is to be deleted and, on a yes, asks
    /// the service to delete it. Nothing is sent for a profile that is applied, nor when the
    /// question is answered with no or there is nobody to ask.
    /// </summary>
    public async Task DeleteProfileAsync(string id)
    {
        if (Row(id) is not { CanDelete: true } row) return;
        var name = row.Name;
        if (Question.AskOrCancel(AskDelete, DeleteQuestion(name, row.Profile.Automatic.Any, HasBattery)) != Answer.Go) return;

        // The question may have stood open for a while. A read of the card's own is waited
        // for; after that the profile must still be one that can be deleted.
        while (_reading)
        {
            var reading = Reading;
            if (reading.IsCompleted) await Task.Yield();
            else await reading;
        }

        if (_calling) return;
        if (Row(id) is not { CanDelete: true } || _client is not { } client || _gpu is not { } gpu)
        {
            Report(ChangedWhileAsking, isError: true, aboutProfiles: true);
            return;
        }

        await RunAsync(client, gpu, new CardCall(
            Methods.DeleteProfile,
            async (service, ct) =>
            {
                // An answer says "deleted"; one that says otherwise is not made into a success.
                var result = await service.DeleteProfileAsync(id, ct);
                return result.Deleted
                    ? new CallAnswer(ProfileDeletedMessage(name))
                    : new CallAnswer(ProfileNotDeletedMessage(name), Failed: true);
            },
            "Not deleted. ", ProfilesNotPermitted,
            ProfileOutcomeUnknown("the profile was deleted"), ProfileConnectionLost("the profile was deleted"))
        {
            Profile = id,
        });
    }

    /// <summary>
    /// The row's first switch: asks the service to apply the profile <paramref name="id"/> by itself
    /// while the PC is plugged in, or on a PC without a battery when Windows starts; or no longer to.
    /// </summary>
    public Task SetProfileAtStartAsync(string id, bool on) => HasBattery
        ? MarkAsync(id, on, "when plugged in", marks => marks.Mains, marks => marks with { Mains = on })
        : MarkAsync(id, on, "when Windows starts", marks => marks.Any, _ => on ? Automatic.Both : Automatic.None);

    /// <summary>The row's switch for the battery.</summary>
    public Task SetProfileOnBatteryAsync(string id, bool on) =>
        MarkAsync(id, on, "on battery", marks => marks.Battery, marks => marks with { Battery = on });

    /// <summary>
    /// Asks the service to change when the profile <paramref name="id"/> is applied by itself.
    /// Everything else about the profile is sent back as it was read, values of a newer service
    /// included, so that the service sees no other change. The switches show what the service has
    /// stored, before and after.
    /// </summary>
    private Task MarkAsync(string id, bool on, string when, Func<Automatic, bool> of, Func<Automatic, Automatic> change)
    {
        var row = Row(id);
        // A click has turned the switch by itself. Whatever comes of the request, it says what is stored.
        row?.ShowStoredMark();
        if (row is null || of(row.Profile.Automatic) == on || !(when == "on battery" ? row.CanSetOnBattery : row.CanSetAtStart)
            || _client is not { } client || _gpu is not { } gpu)
        {
            return Task.CompletedTask;
        }

        var profile = row.Profile;
        var draft = new ProfileDraft(profile.Id, profile.Name, gpu, profile.Values, change(profile.Automatic));
        return RunAsync(client, gpu, new CardCall(
            Methods.PutProfile,
            async (service, ct) => new CallAnswer(
                AtStartMessage(profile.Name, await service.PutProfileAsync(draft, ct), on, when, of)),
            "Not changed. ", ProfilesNotPermitted,
            ProfileOutcomeUnknown("the profile was changed"), ProfileConnectionLost("the profile was changed"))
        {
            Profile = id,
        });
    }

    /// <summary>
    /// What a new profile stores: what the GPU would hold after Apply. The temperature limit's
    /// slider where it can be set; the limits this app has applied now; the moved sliders,
    /// whose value wins. The fans as the Fans page would send them, else as this app applied them;
    /// the V/F curve as the Clocks page would send it (its two numbers, or the points of a custom curve), else
    /// as this app applied it was asked (the shape it was made from, else its points).
    /// </summary>
    private TuningValues ProfileValues()
    {
        var entries = new List<(LimitKind Kind, long Value)>();
        FanSetting? fans = null;
        VfSetting? vfCurve = null;
        if (_canChange && _range is not null) entries.Add((LimitKinds.Temp, _sliderMc));
        if (Selected() is { IsApplied: true, State: { } state })
        {
            entries.AddRange(LimitValues.Known(state.Applied).Where(v => v.Kind != LimitKinds.Temp));
            fans = LimitValues.Fans(state.Applied);
            // What was asked: the shape a curve was made from, else its points.
            vfCurve = LimitValues.VfCurve(state.Applied)?.Asked();
        }

        entries.AddRange(MovedLimits().Select(row => (row.Kind, row.Value)));
        return LimitValues.Make(entries, FansSending() ?? fans, VfSending() ?? vfCurve);
    }
}
