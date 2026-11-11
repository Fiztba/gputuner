using System.Text.Json.Serialization;

namespace GpuTuner.Ipc;

/// <summary>A request: <c>{"id":1,"method":"hello","params":{...}}</c>.</summary>
public sealed record Request<TParams>(ulong Id, string Method, TParams Params);

/// <summary>
/// A response. A success carries <c>result</c> and no <c>error</c>; a failure the reverse.
/// </summary>
public sealed record Response<TResult>(
    ulong Id,
    bool Ok,
    [property: JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)] TResult? Result,
    [property: JsonIgnore(Condition = JsonIgnoreCondition.WhenWritingNull)] ErrorBody? Error = null);

/// <summary>An unsolicited message: <c>{"event":"telemetry","data":{...}}</c>.</summary>
public sealed record EventMessage<TData>(string Event, TData Data);

/// <summary>The service answered a request with <c>ok: false</c>.</summary>
public sealed class ServiceErrorException : Exception
{
    public ServiceErrorException(string method, ErrorCode code, string message)
        : base(message)
    {
        Method = method;
        Code = code;
    }

    /// <summary>The method that was refused.</summary>
    public string Method { get; }

    public ErrorCode Code { get; }
}

/// <summary>The connection to the service ended or the service sent something unreadable.</summary>
public sealed class ServiceDisconnectedException : IOException
{
    public ServiceDisconnectedException(string message, Exception? inner = null)
        : base(message, inner) { }
}
