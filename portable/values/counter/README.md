# oer-portable-values-counter

What a free-running counter says: `Reading`, where it stood, and `Ticks`, a span of its
steps, each at 16, 32 or 64 bits, and `SignedTicks`. Each names its counter by a type its
owner declares, so that two counters' numbers do not meet. `Hertz` is a frequency and
names no counter: a rate binds the two.

It knows no time: a span is one by its counter's rate, `oer-portable-time-values`'s
`CounterRate`. [Clocks, stamps and alarms](../../../docs/time.md) says who counts what.
