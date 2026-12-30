# `host_os`/`arch` are the BUILD host's, so a recorded value holds on one
# machine only: `darwin25` is wrong on Linux and goes stale on the next macOS
# release. What the shim owes is CRuby's own agreement rule: `arch` is
# `<cpu>-<host_os>` with any `-gnu` suffix DROPPED -- a glibc ruby reports
# `host_os` `linux-gnu` beside `arch` `aarch64-linux` -- and both name the
# platform this test is running on.

require "rbconfig"
config = RbConfig::CONFIG
puts config["ruby_version"]
puts config.fetch("host_os").match?(/\A(darwin\d+|linux(-gnu)?)\z/)
puts config["EXEEXT"].inspect
puts config["arch"] == "#{config["host_cpu"]}-#{config["host_os"].delete_suffix("-gnu")}"
puts config["arch"] == RUBY_PLATFORM
puts defined?(RbConfig::CONFIG)
__END__
4.1.0
true
""
true
true
constant
