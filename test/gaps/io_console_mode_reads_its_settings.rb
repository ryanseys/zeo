# io-console 0.9 gives a console mode readers for what it could only set, and
# a raw mode's `min` and `time`.
require "io/console"
p IO::Console::Mode.instance_methods(false).sort
%i[echo echo? min min= time time=].each { p [_1, IO::Console::Mode.instance_method(_1).arity] }
__END__
[:echo, :echo=, :echo?, :min, :min=, :raw, :raw!, :time, :time=]
[:echo, 0]
[:echo?, 0]
[:min, 0]
[:min=, 1]
[:time, 0]
[:time=, 1]
