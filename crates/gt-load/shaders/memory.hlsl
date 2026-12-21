// Memory: a pattern made from each address is written, and later read back
// and compared. A group covers 16 KiB: 64 threads, 16 rows, 16 bytes each.
// The place of a wrong answer is its byte offset in the buffer.

RWByteAddressBuffer memory : register(u1);

#define ROWS 16

// The sixteen bytes that belong at byte offset `at`.
uint4 pattern(uint at)
{
    uint x = mixed((at >> 4) + seed);
    return uint4(x, ~x, x * 0x9E3779B9u, x ^ (x << 13)) ^ flip;
}

uint offset(uint group, uint row, uint thread)
{
    return ((first + group) * ROWS + row) * 1024 + thread * 16;
}

[RootSignature(LAYOUT)]
[numthreads(64, 1, 1)]
void write(uint3 id : SV_GroupID, uint thread : SV_GroupIndex)
{
    uint group = id.y * across + id.x;
    [loop]
    for (uint row = 0; row < ROWS; row++)
    {
        uint at = offset(group, row, thread);
        memory.Store4(at, pattern(at));
    }
    if (thread == 0)
    {
        done();
    }
}

[RootSignature(LAYOUT)]
[numthreads(64, 1, 1)]
void check(uint3 id : SV_GroupID, uint thread : SV_GroupIndex)
{
    uint group = id.y * across + id.x;
    [loop]
    for (uint row = 0; row < ROWS; row++)
    {
        // Backwards, against the order of the writes.
        uint at = offset(group, ROWS - 1 - row, 63 - thread);
        uint4 got = memory.Load4(at);
        uint4 should = pattern(at);
        uint4 off = got != should;
        if (any(off))
        {
            uint word = off.x ? 0 : off.y ? 1 : off.z ? 2 : 3;
            wrong(off.x + off.y + off.z + off.w, at + word * 4, got[word], should[word]);
        }
    }
    if (thread == 0)
    {
        done();
    }
}
