using System.Text.Json;
using System.Text.Json.Nodes;
using Xunit;

namespace GpuTuner.Ipc.Tests;

/// <summary>
/// The profile methods and the <c>profiles</c> event of <see cref="ServiceClient"/>, against a
/// pipe the test serves itself. Nothing here reaches a real service or any hardware.
/// </summary>
public sealed class ProfileClientTests
{
    private const string Gpu = "pci-10de-2860-0100";
    private const string Quiet = "p-3f9a1c0e5b7d2a41";
    private const string Cooler = "p-9c2e77a0d4415b66";

    private static readonly TimeSpan Patience = TimeSpan.FromSeconds(5);

    private static readonly PciIds Model = new(4318, 10336, 4163, 7123, 161);

    private static JsonNode Example(string name) => TuningClientTests.Example(name);

    private static Task<JsonNode> AnswerAsync(Stream server, string requestExample, JsonNode reply) =>
        TuningClientTests.AnswerAsync(server, requestExample, reply);

    [Fact]
    public async Task ListProfilesSendsNoParamsAndReadsEveryField()
    {
        var (client, server) = await ServiceClientTests.ConnectPair();
        await using var _ = client;
        await using var __ = server;

        var call = client.ListProfilesAsync();
        var request = await AnswerAsync(server, "list_profiles.request.json", Example("list_profiles.response.json"));
        var profiles = (await call.WaitAsync(Patience)).Profiles;

        Assert.Equal("{}", request["params"]!.ToJsonString());
        Assert.Equal([Quiet, Cooler], profiles.Select(p => p.Id));

        var quiet = profiles[0];
        Assert.Equal("Quiet", quiet.Name);
        Assert.Equal(Model, quiet.GpuModel);
        Assert.Equal(80000, quiet.Values.GpuTempLimitMc);
        Assert.True(quiet.Automatic.Any);
        Assert.True(quiet.CanApplyAutomatically);
        Assert.Equal(ProfileState.Kept, quiet.State);
        Assert.Null(quiet.StateDetail);
        Assert.Equal(1762790000, quiet.CreatedAtUnixS);
        Assert.Equal(1762790401, quiet.UpdatedAtUnixS);
        Assert.Equal(1762790401, quiet.LastAppliedAtUnixS);

        var cooler = profiles[1];
        Assert.Equal("Cooler", cooler.Name);
        Assert.Equal(76000, cooler.Values.GpuTempLimitMc);
        Assert.False(cooler.Automatic.Any);
        Assert.True(cooler.CanApplyAutomatically);
        Assert.Equal(ProfileState.Failed, cooler.State);
        Assert.Contains("dropped while this profile was on trial", cooler.StateDetail);
        Assert.Equal(1762790200, cooler.LastAppliedAtUnixS);
    }

    [Fact]
    public async Task PutProfileSendsTheDraftWithItsIdWrittenEvenWhenNullAndReadsWhatWasStored()
    {
        var (client, server) = await ServiceClientTests.ConnectPair();
        await using var _ = client;
        await using var __ = server;

        var draft = new ProfileDraft(null, "Evening", Gpu, new TuningValues { GpuTempLimitMc = 82000 }, Automatic.None);
        var call = client.PutProfileAsync(draft);
        var request = await AnswerAsync(server, "put_profile.request.json", Example("put_profile.response.json"));
        var stored = (await call.WaitAsync(Patience)).Profile;

        // A new profile has no id yet, and says so: the field is written as null, not left out.
        Assert.Equal(
            "{\"profile\":{\"id\":null,\"name\":\"Evening\",\"gpu\":\"pci-10de-2860-0100\"," +
            "\"values\":{\"gpu_temp_limit_mc\":82000},\"automatic\":{\"mains\":false,\"battery\":false}}}",
            request["params"]!.ToJsonString());
        Assert.Equal("p-51b0c3d9e8f7a602", stored.Id);
        Assert.Equal("Evening", stored.Name);
        Assert.Equal(Model, stored.GpuModel);
        Assert.Equal(82000, stored.Values.GpuTempLimitMc);
        Assert.False(stored.Automatic.Any);
        Assert.True(stored.CanApplyAutomatically);
        Assert.Equal(ProfileState.Untested, stored.State);
        Assert.Null(stored.StateDetail);
        Assert.Equal(1762790500, stored.CreatedAtUnixS);
        Assert.Null(stored.LastAppliedAtUnixS);       // never applied: null, not zero

        // A change to a stored profile names it by its id.
        var change = client.PutProfileAsync(draft with { Id = stored.Id, Automatic = Automatic.Both });
        var asked = await ServiceClientTests.Receive(server);
        Assert.Equal("put_profile", asked["method"]!.GetValue<string>());
        Assert.Equal("p-51b0c3d9e8f7a602", asked["params"]!["profile"]!["id"]!.GetValue<string>());
        Assert.True(asked["params"]!["profile"]!["automatic"]!["battery"]!.GetValue<bool>());
        var reply = Example("put_profile.response.json");
        reply["id"] = asked["id"]!.GetValue<ulong>();
        reply["result"]!["profile"]!["automatic"]!["mains"] = true;
        await ServiceClientTests.Send(server, reply);
        Assert.True((await change.WaitAsync(Patience)).Profile.Automatic.Mains);

        await Assert.ThrowsAsync<ArgumentNullException>(() => client.PutProfileAsync(null!));
    }

    [Fact]
    public async Task DeleteProfileSendsTheIdAndReadsWhetherItWasDeleted()
    {
        var (client, server) = await ServiceClientTests.ConnectPair();
        await using var _ = client;
        await using var __ = server;

        var call = client.DeleteProfileAsync(Cooler);
        var request = await AnswerAsync(server, "delete_profile.request.json", Example("delete_profile.response.json"));

        Assert.True((await call.WaitAsync(Patience)).Deleted);
        Assert.Equal("{\"id\":\"p-9c2e77a0d4415b66\"}", request["params"]!.ToJsonString());
        await Assert.ThrowsAsync<ArgumentNullException>(() => client.DeleteProfileAsync(null!));
    }

    [Fact]
    public async Task ApplyProfileSendsTheProfileIdInPlaceOfValuesAndReadsTheNewState()
    {
        var (client, server) = await ServiceClientTests.ConnectPair();
        await using var _ = client;
        await using var __ = server;

        var call = client.ApplyProfileAsync(Gpu, Quiet);
        var request = await AnswerAsync(server, "apply_profile.request.json", Example("apply_profile.response.json"));
        var result = await call.WaitAsync(Patience);

        // The apply method, with a profile and no values at all.
        Assert.Equal("apply", request["method"]!.GetValue<string>());
        Assert.Equal(
            "{\"gpu\":\"pci-10de-2860-0100\",\"profile\":\"p-3f9a1c0e5b7d2a41\"}",
            request["params"]!.ToJsonString());
        Assert.Equal(TuningStatus.Applied, result.State.Status);
        Assert.Equal(TuningSource.Profile, result.State.Source);
        Assert.Equal(Quiet, result.State.Profile);
        Assert.Equal(80000, result.State.Applied!.GpuTempLimitMc);
        Assert.Equal(87000, result.State.Before!.GpuTempLimitMc);
        Assert.Empty(result.FirstConfirmed);
        await Assert.ThrowsAsync<ArgumentNullException>(() => client.ApplyProfileAsync(Gpu, null!));

        // An apply of values still names no profile, and its answer carries none.
        var byHand = client.ApplyAsync(Gpu, new TuningValues { GpuTempLimitMc = 80000 });
        request = await AnswerAsync(server, "apply.request.json", Example("apply.response.json"));
        Assert.Null(request["params"]!.AsObject()["profile"]);
        Assert.False(request["params"]!.AsObject().ContainsKey("profile"));
        Assert.Null((await byHand.WaitAsync(Patience)).State.Profile);
    }

    [Fact]
    public async Task KeepSendsTheGpuAndReadsTheKeptProfileAndTheState()
    {
        var (client, server) = await ServiceClientTests.ConnectPair();
        await using var _ = client;
        await using var __ = server;

        var call = client.KeepAsync(Gpu);
        var request = await AnswerAsync(server, "keep.request.json", Example("keep.response.json"));
        var result = await call.WaitAsync(Patience);

        Assert.Equal("{\"gpu\":\"pci-10de-2860-0100\"}", request["params"]!.ToJsonString());
        Assert.Equal(Quiet, result.Profile.Id);
        Assert.Equal(ProfileState.Kept, result.Profile.State);
        Assert.Equal(Gpu, result.State.Gpu);
        Assert.Equal(TuningStatus.Applied, result.State.Status);
        Assert.Equal(TuningSource.Profile, result.State.Source);
        Assert.Equal(Quiet, result.State.Profile);
    }

    [Fact]
    public async Task TheProfilesEventIsRaisedWithTheWholeListAndABadOneIsSkipped()
    {
        var (client, server) = await ServiceClientTests.ConnectPair();
        await using var _ = client;
        await using var __ = server;

        var others = 0;
        var seen = new List<ProfilesEvent>();
        var last = new TaskCompletionSource(TaskCreationOptions.RunContinuationsAsynchronously);
        client.TelemetryReceived += (_, _) => Interlocked.Increment(ref others);
        client.TuningChanged += (_, _) => Interlocked.Increment(ref others);
        client.ProfilesChanged += (_, e) =>
        {
            lock (seen) seen.Add(e);
            if (e.Profiles.Count == 0) last.TrySetResult();
        };

        await ServiceClientTests.Send(server, Example("profiles.event.json"));
        var noList = Example("profiles.event.json");
        noList["data"]!["profiles"] = null;                              // skipped: no list
        await ServiceClientTests.Send(server, noList);
        var noId = Example("profiles.event.json");
        noId["data"]!["profiles"]![1]!["id"] = null;                     // skipped: an entry without an id
        await ServiceClientTests.Send(server, noId);
        var holed = Example("profiles.event.json");
        holed["data"]!["profiles"]![0] = null;                           // skipped: an entry that is not there
        await ServiceClientTests.Send(server, holed);
        var wrongShape = Example("profiles.event.json");
        wrongShape["data"]!["profiles"]![0]!["values"] = "cool";         // skipped: not values
        await ServiceClientTests.Send(server, wrongShape);
        // Skipped: an entry that lacks what no profile can be listed or sent back without.
        foreach (var missing in new[] { "name", "gpu_model", "values" })
        {
            var incomplete = Example("profiles.event.json");
            incomplete["data"]!["profiles"]![1]![missing] = null;
            await ServiceClientTests.Send(server, incomplete);
        }

        var empty = Example("profiles.event.json");
        empty["data"]!["profiles"] = new JsonArray();                    // the last profile was deleted
        await ServiceClientTests.Send(server, empty);

        await last.Task.WaitAsync(Patience);
        Assert.Equal(2, seen.Count);
        Assert.Equal([Quiet, Cooler], seen[0].Profiles.Select(p => p.Id));
        Assert.Equal(ProfileState.Kept, seen[0].Profiles[0].State);
        Assert.Equal(ProfileState.Failed, seen[0].Profiles[1].State);
        Assert.Empty(seen[1].Profiles);
        Assert.Equal(0, others);
        Assert.Equal(7, client.SkippedEvents);
        Assert.True(client.IsConnected);
    }

    [Fact]
    public void AProfileIsCompleteOnlyWithItsIdNameModelAndValues()
    {
        var example = Example("put_profile.response.json")["result"]!["profile"]!;
        Assert.True(example.Deserialize<Profile>(JsonOptions.Wire)!.IsComplete);
        // The check is the client's own and never goes out on the wire.
        Assert.False(JsonSerializer.SerializeToNode(
            example.Deserialize<Profile>(JsonOptions.Wire), JsonOptions.Wire)!.AsObject().ContainsKey("is_complete"));

        foreach (var missing in new[] { "id", "name", "gpu_model", "values" })
        {
            var without = example.DeepClone();
            without[missing] = null;
            Assert.False(without.Deserialize<Profile>(JsonOptions.Wire)!.IsComplete, missing);
            without.AsObject().Remove(missing);
            Assert.False(without.Deserialize<Profile>(JsonOptions.Wire)!.IsComplete, missing);
        }

        // What a profile may do without: a reason for its state, and its times.
        foreach (var optional in new[] { "state_detail", "created_at_unix_s", "updated_at_unix_s", "last_applied_at_unix_s" })
        {
            var without = example.DeepClone();
            without.AsObject().Remove(optional);
            Assert.True(without.Deserialize<Profile>(JsonOptions.Wire)!.IsComplete, optional);
        }
    }

    [Fact]
    public void AProfileWithoutItsStateOrItsAtStartAnswersIsNotReadAtAll()
    {
        // None of the three has a value that could stand for "not said": a missing state must
        // not read as "untested", nor a missing answer as "no".
        foreach (var missing in new[] { "state", "automatic", "can_apply_automatically" })
        {
            var profile = Example("put_profile.response.json")["result"]!["profile"]!;
            profile.AsObject().Remove(missing);
            Assert.Throws<JsonException>(() => profile.Deserialize<Profile>(JsonOptions.Wire));

            var list = Example("list_profiles.response.json")["result"]!;
            list["profiles"]![1]!.AsObject().Remove(missing);
            Assert.Throws<JsonException>(() => list.Deserialize<ListProfilesResult>(JsonOptions.Wire));
        }
    }

    [Fact]
    public async Task EachProfileRefusalReachesTheCallerWithItsCodeAndTheServicesSentence()
    {
        var (client, server) = await ServiceClientTests.ConnectPair();
        await using var _ = client;
        await using var __ = server;

        JsonNode Refusal(string code, string message)
        {
            var refusal = Example("error.response.json");
            refusal["error"]!["code"] = code;
            refusal["error"]!["message"] = message;
            return refusal;
        }

        var draft = new ProfileDraft(null, "Evening", Gpu, new TuningValues { GpuTempLimitMc = 82000 }, Automatic.None);
        var cases = new (string Request, Func<Task> Call, JsonNode Refusal, ErrorCode Code, string Method)[]
        {
            ("put_profile.request.json", () => client.PutProfileAsync(draft),
                Refusal("invalid_params", "this GPU model already has a profile named Evening"),
                ErrorCode.InvalidParams, "put_profile"),
            ("delete_profile.request.json", () => client.DeleteProfileAsync(Cooler),
                Example("error.not_found.response.json"), ErrorCode.NotFound, "delete_profile"),
            ("delete_profile.request.json", () => client.DeleteProfileAsync(Cooler),
                Refusal("not_available", "the profile Cooler is applied; put it back before deleting it"),
                ErrorCode.NotAvailable, "delete_profile"),
            ("apply_profile.request.json", () => client.ApplyProfileAsync(Gpu, Quiet),
                Example("error.gpu_mismatch.response.json"), ErrorCode.GpuMismatch, "apply"),
            ("apply_profile.request.json", () => client.ApplyProfileAsync(Gpu, Quiet),
                Example("error.not_found.response.json"), ErrorCode.NotFound, "apply"),
            ("keep.request.json", () => client.KeepAsync(Gpu),
                Refusal("not_available", "no profile is applied to this GPU, so there is nothing to keep"),
                ErrorCode.NotAvailable, "keep"),
        };
        foreach (var (requestExample, start, refusal, code, method) in cases)
        {
            var call = start();
            await AnswerAsync(server, requestExample, refusal.DeepClone());

            var ex = await Assert.ThrowsAsync<ServiceErrorException>(() => call.WaitAsync(Patience));
            Assert.Equal(code, ex.Code);
            Assert.Equal(method, ex.Method);
            Assert.Equal(refusal["error"]!["message"]!.GetValue<string>(), ex.Message);
            // A refusal is an answer: the connection is still good for the next call.
            Assert.True(client.IsConnected);
        }

        // Without the right to tune, every one of them is "not permitted".
        var denied = Refusal("access_denied", "changing profiles needs a member of the Administrators group");
        var keep = client.KeepAsync(Gpu);
        await AnswerAsync(server, "keep.request.json", denied);
        var notPermitted = await Assert.ThrowsAsync<NotPermittedException>(() => keep.WaitAsync(Patience));
        Assert.Equal("keep", notPermitted.Method);
    }

    [Fact]
    public async Task AnOlderServiceAnswersUnknownMethodToEveryProfileCallAndStaysUsable()
    {
        var (client, server) = await ServiceClientTests.ConnectPair();
        await using var _ = client;
        await using var __ = server;

        var draft = new ProfileDraft(null, "Evening", Gpu, new TuningValues { GpuTempLimitMc = 82000 }, Automatic.None);
        var calls = new (string Request, Func<Task> Call)[]
        {
            ("list_profiles.request.json", () => client.ListProfilesAsync()),
            ("put_profile.request.json", () => client.PutProfileAsync(draft)),
            ("delete_profile.request.json", () => client.DeleteProfileAsync(Cooler)),
            ("keep.request.json", () => client.KeepAsync(Gpu)),
            // A service that knows apply but not profiles finds no values and says so
            // differently; one that knows neither answers this.
            ("apply_profile.request.json", () => client.ApplyProfileAsync(Gpu, Quiet)),
        };
        foreach (var (requestExample, start) in calls)
        {
            var call = start();
            var request = await AnswerAsync(server, requestExample, Example("error.response.json"));

            var ex = await Assert.ThrowsAsync<OlderServiceException>(() => call.WaitAsync(Patience));
            Assert.Equal(request["method"]!.GetValue<string>(), ex.Method);
            Assert.True(client.IsConnected);
        }

        // Everything the older service does know still works on the same connection.
        var controls = client.GetControlsAsync(Gpu);
        await AnswerAsync(server, "get_controls.request.json", Example("get_controls.response.json"));
        Assert.Equal(5, (await controls.WaitAsync(Patience)).Controls.Count);
    }

    [Fact]
    public void TheNewStatesSourcesAndStatusHaveTheirWireNames()
    {
        foreach (var (wire, state) in new[]
                 {
                     ("untested", ProfileState.Untested),
                     ("on_trial", ProfileState.OnTrial),
                     ("kept", ProfileState.Kept),
                     ("failed", ProfileState.Failed),
                     ("suspect", ProfileState.Suspect),
                 })
        {
            Assert.Equal(state, JsonSerializer.Deserialize<ProfileState>($"\"{wire}\"", JsonOptions.Wire));
            Assert.Equal($"\"{wire}\"", JsonSerializer.Serialize(state, JsonOptions.Wire));
        }

        // A state a newer service adds does not cost the whole list.
        Assert.Equal(ProfileState.Other, JsonSerializer.Deserialize<ProfileState>("\"validated\"", JsonOptions.Wire));

        Assert.Equal(TuningSource.Profile, JsonSerializer.Deserialize<TuningSource>("\"profile\"", JsonOptions.Wire));
        Assert.Equal(TuningSource.StartUp, JsonSerializer.Deserialize<TuningSource>("\"start_up\"", JsonOptions.Wire));
        Assert.Equal("\"start_up\"", JsonSerializer.Serialize(TuningSource.StartUp, JsonOptions.Wire));
        Assert.Equal("\"profile\"", JsonSerializer.Serialize(TuningSource.Profile, JsonOptions.Wire));

        // "unknown" is a status of its own, the service's word for "the journal cannot be
        // read"; it is not where a status this version has never heard of ends up.
        Assert.Equal(TuningStatus.Unknown, JsonSerializer.Deserialize<TuningStatus>("\"unknown\"", JsonOptions.Wire));
        Assert.Equal("\"unknown\"", JsonSerializer.Serialize(TuningStatus.Unknown, JsonOptions.Wire));
        Assert.Equal(TuningStatus.Other, JsonSerializer.Deserialize<TuningStatus>("\"validating\"", JsonOptions.Wire));
        Assert.Equal(ErrorCode.NotFound, JsonSerializer.Deserialize<ErrorCode>("\"not_found\"", JsonOptions.Wire));
    }

    [Fact]
    public void TheStatesProfileIsLeftOffTheWireWhenThereIsNoneAndReadWhenThereIsOne()
    {
        // Slice 1 states carry no profile and must go back out without one.
        var byHand = Example("apply.response.json")["result"]!["state"]!;
        var read = byHand.Deserialize<TuningState>(JsonOptions.Wire)!;
        Assert.Null(read.Profile);
        Assert.False(JsonSerializer.SerializeToNode(read, JsonOptions.Wire)!.AsObject().ContainsKey("profile"));

        var fromProfile = Example("apply_profile.response.json")["result"]!["state"]!;
        read = fromProfile.Deserialize<TuningState>(JsonOptions.Wire)!;
        Assert.Equal(Quiet, read.Profile);
        Assert.Equal(Quiet, JsonSerializer.SerializeToNode(read, JsonOptions.Wire)!["profile"]!.GetValue<string>());

        // At start-up the service applies a profile by itself.
        fromProfile["source"] = "start_up";
        read = fromProfile.Deserialize<TuningState>(JsonOptions.Wire)!;
        Assert.Equal(TuningSource.StartUp, read.Source);
        Assert.Equal(Quiet, read.Profile);

        // What is applied is not known: a state of its own, with nothing claimed.
        var unknown = Example("revert.response.json")["result"]!["state"]!;
        unknown["status"] = "unknown";
        read = unknown.Deserialize<TuningState>(JsonOptions.Wire)!;
        Assert.Equal(TuningStatus.Unknown, read.Status);
        Assert.Null(read.Applied);
        Assert.Null(read.Profile);
    }

    [Fact]
    public void AProfileOfANewerServiceIsStillReadAndWhatItAddsIsNotLost()
    {
        var profile = Example("put_profile.response.json")["result"]!["profile"]!;
        profile["state"] = "validated";
        profile["validation"] = new JsonObject { ["score"] = 9120 };
        profile["values"]!["memory_clock_offset_khz"] = 250000;
        profile.AsObject().Remove("created_at_unix_s");

        var read = profile.Deserialize<Profile>(JsonOptions.Wire)!;
        Assert.Equal(ProfileState.Other, read.State);
        Assert.Equal(82000, read.Values.GpuTempLimitMc);
        Assert.True(read.Values.HasOther);
        Assert.Null(read.CreatedAtUnixS);                 // missing, so null: never zero
        Assert.Equal(1762790500, read.UpdatedAtUnixS);

        // Sent back in a draft, the value this version does not know goes out unchanged, so a
        // change of the name or of "apply at start" does not strip it from the profile.
        var draft = new ProfileDraft(read.Id, read.Name, Gpu, read.Values, Automatic.Both);
        Assert.Equal(
            "{\"id\":\"p-51b0c3d9e8f7a602\",\"name\":\"Evening\",\"gpu\":\"pci-10de-2860-0100\"," +
            "\"values\":{\"gpu_temp_limit_mc\":82000,\"memory_clock_offset_khz\":250000},\"automatic\":{\"mains\":true,\"battery\":true}}",
            JsonSerializer.Serialize(draft, JsonOptions.Wire));

        // Whether a profile may be applied at start has no catch-all: it is true or false.
        profile["can_apply_automatically"] = "maybe";
        Assert.Throws<JsonException>(() => profile.Deserialize<Profile>(JsonOptions.Wire));
    }
}
