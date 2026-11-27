using System.IO.Pipes;
using Xunit;

namespace GpuTuner.Ipc.Tests;

/// <summary>The check on who serves the pipe, made before the client writes anything.</summary>
public sealed class PipeOwnerTests
{
    private const string Me = "S-1-5-21-1111111111-2222222222-3333333333-1001";
    private const string SomeoneElse = "S-1-5-21-1111111111-2222222222-3333333333-1002";

    private static string UniquePipe() => "GPUTuner2.Test." + Guid.NewGuid().ToString("N");

    private static NamedPipeServerStream Server(string name) => new(
        name, PipeDirection.InOut, 1, PipeTransmissionMode.Byte, PipeOptions.Asynchronous);

    [Theory]
    [InlineData(PipeOwner.SystemSid)]
    [InlineData(PipeOwner.AdministratorsSid)]
    [InlineData(Me)]
    public void SystemAdministratorsAndTheUsersOwnAccountAreTrusted(string owner)
    {
        Assert.True(PipeOwner.IsTrusted(owner, Me));
        Assert.Null(PipeOwner.Refusal(owner, Me));
    }

    [Theory]
    [InlineData(SomeoneElse)]           // another user of this PC
    [InlineData("S-1-5-19")]            // LocalService
    [InlineData("S-1-5-20")]            // NetworkService
    [InlineData("S-1-1-0")]             // Everyone
    [InlineData("S-1-5-11")]            // Authenticated Users
    [InlineData("S-1-5-32-545")]        // Users
    [InlineData("S-1-5-32-5440")]       // starts like Administrators
    [InlineData("S-1-5-180")]           // starts like SYSTEM
    [InlineData(Me + "0")]              // starts like the user's own
    [InlineData("s-1-5-18")]            // not a SID as Windows writes it
    [InlineData(" S-1-5-18")]
    [InlineData("")]
    [InlineData(null)]
    public void AnyOtherOwnerIsRefused(string? owner)
    {
        Assert.False(PipeOwner.IsTrusted(owner, Me));
        Assert.NotNull(PipeOwner.Refusal(owner, Me));
    }

    [Fact]
    public void AnElevatedClientTrustsNoPipeOfItsOwnAccount()
    {
        // Not elevated: a service the same user started by hand is trusted.
        Assert.Equal(Me, PipeOwner.OwnAccount(elevated: false, Me));
        Assert.True(PipeOwner.IsTrusted(Me, PipeOwner.OwnAccount(elevated: false, Me)));
        // Elevated: a pipe owned by the same account may be a program without elevation
        // that took the name. Only SYSTEM and Administrators count.
        Assert.Null(PipeOwner.OwnAccount(elevated: true, Me));
        Assert.False(PipeOwner.IsTrusted(Me, PipeOwner.OwnAccount(elevated: true, Me)));
        Assert.NotNull(PipeOwner.Refusal(Me, PipeOwner.OwnAccount(elevated: true, Me)));
        Assert.True(PipeOwner.IsTrusted(PipeOwner.SystemSid, PipeOwner.OwnAccount(elevated: true, Me)));
        Assert.True(PipeOwner.IsTrusted(PipeOwner.AdministratorsSid, PipeOwner.OwnAccount(elevated: true, Me)));
    }

    [Theory]
    [InlineData(null)]
    [InlineData("")]
    public void AnUnknownOwnSidLeavesOnlySystemAndAdministrators(string? ownSid)
    {
        Assert.True(PipeOwner.IsTrusted(PipeOwner.SystemSid, ownSid));
        Assert.True(PipeOwner.IsTrusted(PipeOwner.AdministratorsSid, ownSid));
        Assert.False(PipeOwner.IsTrusted(Me, ownSid));
        // An owner that could not be read never matches an own SID that could not be read.
        Assert.False(PipeOwner.IsTrusted(ownSid, ownSid));
    }

    [Fact]
    public void TheRefusalNamesTheOwnerAndSaysAnotherProgramAnswers()
    {
        var refusal = PipeOwner.Refusal(SomeoneElse, Me)!;
        Assert.Contains("Another program is answering on the GPUTuner service's pipe name", refusal);
        Assert.Contains(SomeoneElse, refusal);
        Assert.DoesNotContain(Me, refusal);

        var unread = PipeOwner.Refusal(null, Me, "Access is denied.")!;
        Assert.Contains("Another program may be answering on the GPUTuner service's pipe name", unread);
        Assert.Contains("could not be read (Access is denied)", unread);
        Assert.Contains("could not be read,", PipeOwner.Refusal(null, Me)!);
    }

    [Fact]
    public async Task APipeTheTestServesItselfIsAccepted()
    {
        var name = UniquePipe();
        await using var server = Server(name);
        var accept = server.WaitForConnectionAsync();

        var result = await ServiceClient.ConnectAsync(TimeSpan.FromSeconds(5), name);
        await accept;

        // The owner is this test's own account (or Administrators when the run is elevated).
        Assert.True(result.ServiceRunning, result.Reason);
        Assert.Null(result.Reason);
        await result.Client!.DisposeAsync();
    }

    [Fact]
    public async Task TheOwnerIsReadOnTheClientEndOfAConnectedPipe()
    {
        var name = UniquePipe();
        await using var server = Server(name);
        var accept = server.WaitForConnectionAsync();
        await using var client = new NamedPipeClientStream(
            Protocol.PipeServer, name, PipeDirection.InOut, PipeOptions.Asynchronous);
        await client.ConnectAsync(TimeSpan.FromSeconds(5), CancellationToken.None);
        await accept;

        var me = PipeOwner.CurrentUserSid();
        var owner = PipeOwner.ReadOwnerSid(client);

        Assert.NotNull(me);
        Assert.StartsWith("S-1-", owner);
        Assert.True(owner == me || owner == PipeOwner.AdministratorsSid, $"Unexpected owner {owner}.");
        Assert.True(PipeOwner.IsTrusted(owner, me));
        // The same pipe seen by an account that is none of the three would be refused.
        Assert.Equal(owner == PipeOwner.AdministratorsSid, PipeOwner.IsTrusted(owner, SomeoneElse));
    }

    [Fact]
    public async Task AForeignOwnerClosesThePipeWithoutWritingToIt()
    {
        var name = UniquePipe();
        await using var server = Server(name);
        var accept = server.WaitForConnectionAsync();

        var result = await ServiceClient.ConnectCheckedAsync(
            TimeSpan.FromSeconds(5), name, _ => SomeoneElse, () => Me, CancellationToken.None);
        await accept;

        Assert.False(result.ServiceRunning);
        Assert.Null(result.Client);
        Assert.Contains("Another program is answering", result.Reason);
        Assert.Contains(SomeoneElse, result.Reason);
        // The server sees the end of the stream and not one byte before it.
        var buffer = new byte[16];
        var read = await server.ReadAsync(buffer).AsTask().WaitAsync(TimeSpan.FromSeconds(5));
        Assert.Equal(0, read);
    }

    [Fact]
    public async Task AnOwnerThatCannotBeReadClosesThePipeWithoutWritingToIt()
    {
        var name = UniquePipe();
        await using var server = Server(name);
        var accept = server.WaitForConnectionAsync();

        var result = await ServiceClient.ConnectCheckedAsync(
            TimeSpan.FromSeconds(5), name,
            _ => throw new UnauthorizedAccessException("Access is denied."), () => Me, CancellationToken.None);
        await accept;

        Assert.False(result.ServiceRunning);
        Assert.Contains("owner could not be read (Access is denied)", result.Reason);
        var buffer = new byte[16];
        var read = await server.ReadAsync(buffer).AsTask().WaitAsync(TimeSpan.FromSeconds(5));
        Assert.Equal(0, read);
    }

    [Fact]
    public async Task TheOwnerCheckSeesTheConnectedPipeBeforeAnythingIsSent()
    {
        var name = UniquePipe();
        await using var server = Server(name);
        var accept = server.WaitForConnectionAsync();
        var connectedWhenAsked = false;

        var result = await ServiceClient.ConnectCheckedAsync(
            TimeSpan.FromSeconds(5), name,
            pipe =>
            {
                connectedWhenAsked = pipe.IsConnected;
                return PipeOwner.ReadOwnerSid(pipe);
            },
            PipeOwner.CurrentUserSid, CancellationToken.None);
        await accept;
        var client = result.Client!;

        Assert.True(connectedWhenAsked);
        // Connecting alone sends nothing: the first bytes the server reads are the first call.
        var hello = client.HelloAsync("test");
        var frame = await Framing.ReadFrameAsync(server);
        Assert.Contains("\"method\":\"hello\"", System.Text.Encoding.UTF8.GetString(frame!));
        Assert.False(hello.IsCompleted);
        await client.DisposeAsync();
        await Assert.ThrowsAsync<ServiceDisconnectedException>(() => hello);
    }
}
