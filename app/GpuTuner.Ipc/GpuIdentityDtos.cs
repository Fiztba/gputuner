namespace GpuTuner.Ipc;

public sealed record PciIds(
    long VendorId, long DeviceId, long? SubsystemVendorId, long? SubsystemDeviceId, long? RevisionId);

public sealed record BusLocation(long Domain, long Bus, long Device, long Function);

public sealed record DriverInfo(string? Version, string? Branch, string? Date);

/// <summary>Static facts about one GPU. <see cref="Id"/> is the opaque handle used in requests.</summary>
public sealed record GpuIdentity(
    string Id,
    GpuVendor Vendor,
    string Name,
    PciIds? Pci,
    BusLocation? Bus,
    string? VbiosVersion,
    DriverInfo? Driver,
    long? MemoryTotalBytes,
    bool? IsMobile);
