[api-key]: <../../../../glossary/api-key.md>
[basin]: <../../../../glossary/basin.md>
[flow]: <../../../../glossary/flow.md>
[grant]: <../../../../glossary/grant.md>
[jet]: <../../../../glossary/jet.md>
[measurements]: <measurements.json>

# Authorization measurements

AMD Ryzen 7 4800U, Linux, release build, 2026-12-23. An in-process S3 adds the stated
latency to every request, and the server's own files are in memory unless noted.

## Checks

64 clients leave 16 deltaflow requests unanswered each, one 256-byte event per request.
Requests per second, as means of three 3-second runs:

| Authorization | 30 ms | No added latency |
| --- | ---: | ---: |
| Off | 6,503 | 15,870 |
| One *API key*[~][api-key], one *grant*[~][grant] on everything | 6,506 | 15,909 |
| The same, among 200 such keys | 6,563 | 14,414 |
| One *API key*[~][api-key], a *grant*[~][grant] on each of the 64 *Flows*[~][flow] | 6,535 | 16,966 |

Runs without added latency differ from each other by up to 28%, so none of these
differences shows a cost. Nor does a lone request's median, 75 ms with or without a key.

## Changes

One administrator makes 20 keys, each once the last is in effect everywhere:

| S3 latency | Files | p50 ms | Longest ms |
| ---: | --- | ---: | ---: |
| None | memory | 39 | 81 |
| 30 ms | memory | 225 | 269 |
| 100 ms | memory | 646 | 730 |
| None | encrypted SSD | 140 | 182 |
| 30 ms | encrypted SSD | 320 | 373 |

A change takes three events, one after another: the *Basin's*[~][basin], the *Jet's*[~][jet],
and the *Basin's*[~][basin] confirmation. Each takes a probe and a PUT, so S3's share is six round trips.
Other requests go on meanwhile.

See the *raw measurements*[~][measurements].
