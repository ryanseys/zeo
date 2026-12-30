# Run the Ruby specs

[ruby/spec](https://github.com/ruby/spec) is the suite ruby itself is held
to. zeo's own corpus is programs zeo's authors chose, so ruby/spec is the
better answer to "how close is it".

```console
$ cargo xtask spec                              # language and core
$ cargo xtask spec core/array                   # one class
$ cargo xtask spec core/array/first_spec.rb -v  # one file, with whole messages
```

The first run fetches the suite that `crates/xtask/ruby-spec.lock` pins. Each
spec file runs in a zeo process of its own. `ZEO_BIN` names the zeo to run;
without it a release build is made first.

## The known failures

`test/spec/` lists every example that does not pass, one file per spec
directory. A run compares itself with the list:

| It says | It means | What to do |
|---|---|---|
| `NEW FAILURE` | an example that passed does not any more. This fails the run | fix it |
| `FIXED` | a listed example passes | take it off the list |
| `UNCOVERED` | a file that never finished does now, and this example in it fails | record it |

Only a regression fails, so a pull request does not break when another one
fixes examples. Record what yours fixes: until then nothing guards it.

```console
$ cargo xtask spec --write core/array
$ git diff test/spec/
```

Read that diff. A removed row is the point of the change; an added row is a
regression you are about to record as normal.

A row that starts with `~` may pass or fail: the example's answer changes from
run to run. `--write --runs 3` finds those. `! does not finish` is a file that
crashes zeo or runs out of time, and every example in it counts as failing.

## The machine matters

CI checks the lists on Linux as an ordinary user. A few examples answer
differently as root, without IPv6, or on macOS. When the list and your machine
disagree about an example you did not touch, record from CI's own run. A job's
log is enough, and so are the `spec-1` to `spec-4` artifacts:

```console
$ gh run view --job <id> --log > shard-1.log
$ cargo xtask spec --write --from shard-1.log
```

## Is it zeo, or the suite?

```console
$ cargo xtask spec core/array --ruby /opt/ruby-4.1.0/bin/ruby
```

runs a real ruby in zeo's place and prints what it fails. The suite is written
for every supported ruby at once, and asks the running one its version, so it
may be newer than the ruby zeo targets.
