// What every shader of the load shares: the root signature, what a
// submission is asked, what it answers, and the mixing step.
//
// `answer` holds six numbers, zeroed before each submission:
//   0  how many answers were wrong
//   4  how many groups did their work
//   8  where the first wrong answer was (see each shader)
//  12  what it was
//  16  what it should have been
//  20  how many wrong answers have been counted into 8 to 16 (0, or more)

#define LAYOUT "RootConstants(num32BitConstants=6, b0), UAV(u0), UAV(u1)"

cbuffer Ask : register(b0)
{
    uint seed;      // makes this submission's work different from the last
    uint rounds;    // how long each group works
    uint expected;  // the answer, where the caller knows it
    uint across;    // how many groups the submission is wide
    uint first;     // memory: the first group's place in the buffer
    uint flip;      // memory: 0, or all ones for the opposite pattern
};

RWByteAddressBuffer answer : register(u0);

// Mixes the bits of a number so that every bit of the input can change every
// bit of the result. Reversible, so two different inputs never meet. The
// same step is in `src/answer.rs`; the two have to stay the same.
uint mixed(uint x)
{
    x ^= x >> 15;
    x *= 0x9E3779B9u;
    x ^= x >> 13;
    x *= 0x6A09E667u;
    x ^= x >> 16;
    return x;
}

// Notes `count` wrong answers, and the first of the submission in full.
void wrong(uint count, uint place, uint got, uint should)
{
    uint before;
    answer.InterlockedAdd(0, count);
    answer.InterlockedAdd(20, 1, before);
    if (before == 0)
    {
        answer.Store3(8, uint3(place, got, should));
    }
}

void done()
{
    answer.InterlockedAdd(4, 1);
}
