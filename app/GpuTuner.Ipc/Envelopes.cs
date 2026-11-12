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
public class ServiceErrorException : Exception
{
    /// <summary>Builds the most specific exception type for <paramref name="code"/>.</summary>
    public static ServiceErrorException Create(string method, ErrorCode code, string message) =>
        code switch
        {
            ErrorCode.AccessDenied => new NotPermittedException(method, message),
            ErrorCode.ServiceNotElevated => new ServiceNotElevatedException(method, message),
            ErrorCode.UnknownMethod => new OlderServiceException(method, message),
            _ => new ServiceErrorException(method, code, message),
        };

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

/// <summary>
/// The service refused a request because the access level of this Windows user does not allow
/// it (wire code <c>access_denied</c>). The service decides from the caller's token; the window
/// can only explain and offer to run as an administrator.
/// </summary>
public sealed class NotPermittedException : ServiceErrorException
{
    public NotPermittedException(string method, string message)
        : base(method, ErrorCode.AccessDenied, message) { }
}

/// <summary>
/// The service could not store machine settings because the service itself is not running with
/// administrator rights (wire code <c>service_not_elevated</c>). Nothing the caller's own
/// account does changes that: the service has to be installed, with
/// <c>gputuner service install</c> from an administrator terminal. The technical cause is in
/// the service's log.
/// </summary>
public sealed class ServiceNotElevatedException : ServiceErrorException
{
    public ServiceNotElevatedException(string method, string message)
        : base(method, ErrorCode.ServiceNotElevated, message) { }
}

/// <summary>
/// The service does not know a method this client asked for (wire code <c>unknown_method</c>):
/// the installed service is older than this client. Nothing is wrong with the connection, and
/// every method the service does know keeps working; only what needs the newer method is
/// missing until the service is installed again with <c>gputuner service install</c> from an
/// administrator terminal.
/// </summary>
public sealed class OlderServiceException : ServiceErrorException
{
    public OlderServiceException(string method, string message)
        : base(method, ErrorCode.UnknownMethod, message) { }
}

/// <summary>The connection to the service ended or the service sent something unreadable.</summary>
public sealed class ServiceDisconnectedException : IOException
{
    public ServiceDisconnectedException(string message, Exception? inner = null)
        : base(message, inner) { }
}
