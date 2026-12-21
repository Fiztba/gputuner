// Integers: every group works out the same number from the same seed. The
// CPU works it out too (`src/answer.rs`), and integer results are exact, so
// `expected` is the right answer and not a guess.

groupshared uint folded;

[RootSignature(LAYOUT)]
[numthreads(64, 1, 1)]
void work(uint3 group : SV_GroupID, uint thread : SV_GroupIndex)
{
    if (thread == 0)
    {
        folded = 0;
    }
    GroupMemoryBarrierWithGroupSync();

    uint x = mixed(seed ^ (thread + 1));
    [loop]
    for (uint i = 0; i < rounds; i++)
    {
        x = mixed(x + i);
    }
    // The thread's number goes in again, so that two threads that are wrong
    // alike do not cancel out.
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
