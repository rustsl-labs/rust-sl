# Rounds that can be repeated

`crates/sl-game/src/golden.rs` and `golden/garbage.rs` play 23 rounds in which nothing is left to
chance. In two of them up to 100 clients walk recorded paths, talk, open doors, pick things up and
drop them, while dummies fight and an admin starts waves, the warhead and decontamination. In the
other 21 clients send all kinds of messages, sensible ones and garbage. For every frame they write
a hash of everything every client was sent and one of the place of every object.

So two versions of the server that behave the same give the same files. After a change that should
only save time:

```sh
# What the clients walk. Once is enough. Every program below comes from `--no-run`, which prints where it is.
PATHS=/tmp/paths.bin PLAYERS=250 SECONDS=130 cargo test --release -p sl-game record_paths -- --ignored

cargo test --release -p sl-game --no-run
tools/rounds/rounds.sh <the test program before the change> /tmp/before /tmp/paths.bin
tools/rounds/rounds.sh <the test program after it> /tmp/after /tmp/paths.bin
diff -r /tmp/before /tmp/after && echo the same
```

If a round differs, the first line that does is the frame. `TRACE=<file> DETAIL=<from>-<to>` writes
down the messages and places of these frames themselves; `rounds.sh` shows how a single round is
started.

Randomness has to come from `crate::chance` or `unity_random` for this, and the time of a frame from
`Server::local_time`.
