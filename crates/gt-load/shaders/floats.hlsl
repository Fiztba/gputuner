// Floats: every group works out the same number from the same seed, with
// multiplications and additions of 32-bit floats. Direct3D allows a result
// to be rounded either way, so `expected` is what this GPU answered before
// (`src/run.rs`), never a number from elsewhere.
//
// The step is x' = r * (x - x * x) with r below 4: it stays inside 0 to 1
// for ever, never reaches a number that is flushed to zero, and one wrong
// bit anywhere changes everything after it.

groupshared uint folded;

static const float4 R0 = float4(3.871, 3.902, 3.923, 3.944);
static const float4 R1 = float4(3.885, 3.911, 3.937, 3.958);
static const float4 R2 = float4(3.892, 3.917, 3.941, 3.963);
static const float4 R3 = float4(3.899, 3.929, 3.951, 3.972);

// Four starting values between 0.1 and 0.9.
float4 start(uint x)
{
    uint4 bits = uint4(mixed(x), mixed(x + 1), mixed(x + 2), mixed(x + 3)) & 0x7FFFFF;
    return 0.1 + 0.8 * (float4(bits) / 8388608.0);
}

uint digest(float4 x)
{
    uint4 bits = asuint(x);
    return mixed(mixed(mixed(mixed(bits.x) ^ bits.y) ^ bits.z) ^ bits.w);
}

[RootSignature(LAYOUT)]
[numthreads(64, 1, 1)]
void work(uint3 group : SV_GroupID, uint thread : SV_GroupIndex)
{
    if (thread == 0)
    {
        folded = 0;
    }
    GroupMemoryBarrierWithGroupSync();

    uint own = mixed(seed ^ (thread + 1));
    float4 a = start(own);
    float4 b = start(own + 4);
    float4 c = start(own + 8);
    float4 d = start(own + 12);
    [loop]
    for (uint i = 0; i < rounds; i++)
    {
        a = R0 * mad(-a, a, a);
        b = R1 * mad(-b, b, b);
        c = R2 * mad(-c, c, c);
        d = R3 * mad(-d, d, d);
    }
    uint x = mixed(mixed(mixed(digest(a)) ^ digest(b)) ^ digest(c)) ^ digest(d);
    uint before;
    InterlockedXor(folded, mixed(x + thread), before);

    GroupMemoryBarrierWithGroupSync();
    if (thread == 0)
    {
        uint got = folded;
        if (got != expected)
        {
            wrong(1, group.y * across + group.x, got, expected);
        }
        done();
    }
}
