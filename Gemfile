# frozen_string_literal: true

# Every gem zeo depends on, in the one format ruby already reads.
#
# The same lock answers two questions that used to be answered separately,
# and therefore differently:
#
#   * what the compiler VENDORS as its bundled-gem set, and
#   * what the ruby ORACLE resolves when a golden is blessed against it.
#
# When those two drifted apart a golden recorded a difference between two
# library versions and called it a zeo bug. `json` is the case that forced
# this: zeo shipped 2.21.2's parser while the oracle resolved whatever the
# machine had, and the two disagree about a line counter.
#
# EVERY GEM IS PINNED EXACTLY, at the release ruby 4.1.0 ships where it ships
# one. Both halves of that matter. Exact, because a range lets a rebuild
# resolve differently from the one the goldens were blessed against, which is
# the drift this file exists to stop. What ruby ships, because the target is a
# program that behaves as it does under ruby 4.1.0, and a newer library is a
# difference nobody asked for. It also keeps `bundler/setup` quiet in the
# oracle: a default gem RubyGems activated at boot cannot be swapped for
# another release of itself.
#
# Moving the set forward is a deliberate act: re-resolve, read the lock
# diff, run the golden suite. Nothing floats on its own.
#
# No `ruby` directive. The oracle's ruby is pinned in `.ruby-version`, and a
# `ruby` line here would additionally refuse the lock on any machine running
# a different one -- including every machine that never needs ruby at all,
# which is now all of them but a bless.

source "https://rubygems.org"

# --- What zeo ships -------------------------------------------------------
#
# One line per bundled library. zeo resolves these out of `vendor/gems`, so
# this list IS its payload. Four names need saying:
#
#   rubygems     `rubygems-update` is the only published gem carrying the
#                `lib/rubygems/**` tree. `cargo xtask deps` fetches that tree
#                from the git tag instead, because the gem store cannot
#                supply the bundler that fills it, so the line here states
#                the version rather than the source of the files.
#                `rubygems-update`'s own require_paths deliberately is not
#                `lib` -- that is what stops it shadowing the running
#                RubyGems -- so a store copy could not be loaded anyway.
#   bundler      no line of its own. `rubygems-update` ships the whole
#                `bundler/` subtree at the same version. A `gem "bundler"`
#                line would additionally force every contributor to run
#                exactly that bundler.
#   socket, pty, monitor
#                absent. ruby carries these as `ext/socket`, `ext/pty` and
#                `ext/monitor`, with no gemspec at any point in its history,
#                so they are extensions rather than gems and there is nothing
#                to pin. Their Ruby halves are zeo-authored and live beside
#                the Rust that implements them.
#
# A library zeo implements in Rust (json, psych, ffi, ...) still has a line.
# The lock is what the ORACLE resolves, and it is what `ZEO_DISABLE_BUILTIN`
# makes it possible to run; in an ordinary compile zeo's own half wins the
# name.

gem "abbrev", "0.1.2"
gem "base64", "0.3.0"
gem "benchmark", "0.5.0"
gem "bigdecimal", "4.1.4"
gem "csv", "3.4.0"
gem "date", "3.7.1"
gem "debug", "1.13.3"
gem "delegate", "0.7.0"
gem "did_you_mean", "2.0.0"
gem "digest", "3.3.1"
gem "drb", "2.3.2"
gem "english", "0.8.1"
gem "erb", "6.1.0"
gem "error_highlight", "0.7.4"
gem "ffi", "1.17.4"
gem "fiddle", "1.1.9"
gem "fileutils", "1.8.2"
gem "find", "0.2.0"
gem "forwardable", "1.4.0"
gem "getoptlong", "0.2.1"
gem "ipaddr", "1.3.2"
gem "irb", "1.19.0"
gem "json", "3.3.2"
gem "logger", "1.7.0"
gem "matrix", "0.4.3"
gem "minitest", "6.1.0"
gem "mutex_m", "0.3.0"
gem "net-http", "0.11.1"
gem "net-imap", "0.7.0"
gem "net-protocol", "0.4.0"
gem "net-smtp", "0.5.2"
gem "nkf", "0.3.0"
gem "observer", "0.1.2"
gem "open-uri", "0.5.0"
gem "open3", "0.3.1"
gem "openssl", "4.1.0"
gem "optparse", "0.8.1"
gem "ostruct", "0.6.3"
gem "power_assert", "3.1.1"
gem "pp", "0.6.4"
gem "prettyprint", "0.2.1"
gem "prime", "0.1.4"
gem "prism", "2.3.0"
gem "pstore", "0.3.0"
gem "psych", "5.5.4"
gem "racc", "1.8.1"
gem "rake", "13.4.2"
gem "readline", "0.0.4"
gem "reline", "0.8.0"
gem "repl_type_completor", "0.1.18"
gem "resolv", "0.8.3"
gem "resolv-replace", "0.2.0"
gem "rexml", "3.5.2"
gem "rss", "0.3.4"
gem "ruby2_keywords", "0.0.5"
# The gem to watch when a lock bump breaks something. RubyGems loads before
# bundler, so `Gem::VERSION` in the ORACLE is whatever the running ruby
# ships and no Gemfile can change it. zeo reports the version it vendors
# from here, so this has to name the one ruby 4.1.0 ships. bundler rides the
# same release and stays in step with it.
gem "rubygems-update", "4.1.4"
gem "securerandom", "0.4.1"
gem "shellwords", "0.3.0"
gem "singleton", "0.3.0"
gem "stringio", "3.2.3"
gem "syntax_suggest", "3.1.0"
gem "strscan", "3.2.1"
gem "syslog", "0.4.0"
gem "tempfile", "0.3.2"
gem "test-unit", "3.8.0"
gem "time", "0.5.0"
gem "timeout", "0.6.1"
gem "tmpdir", "0.3.2"
gem "tsort", "0.2.0"
gem "typeprof", "0.33.3"
gem "un", "0.4.0"
gem "uri", "1.1.4"
gem "weakref", "0.1.4"
gem "zlib", "3.3.3"

# --- Pulled in by the gems above, and named so they cannot float ----------
#
# The resolver reaches these anyway. Naming them puts them under the same
# exact-pin rule as everything else, so a move shows up as a line here
# rather than as a silent transitive change. `io-console` is the one that
# can actually move a golden: it rides under reline.
#
# `rbs` is pinned but NOT shipped -- see `NOT_SHIPPED` in
# `crates/zeo/src/gems/bundled.rs` for why. The pin still holds the oracle to
# one release.
gem "io-console", "0.9.6"
gem "rbs", "4.4.0"
gem "rdoc", "8.2.0"

# --- What only the oracle needs -------------------------------------------
#
# Not vendored, so no `gems/<name>/` and nothing for the equivalence check to
# compare against. A group is documentation only: bundler writes no group
# into the lock.
group :oracle do
  gem "rspec", "3.13.2"
end
