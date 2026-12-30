# What a process ends with: a status an at_exit handler or the EXIT trap chose
# outranks the body's, a signal outranks both, and each handler finds the
# exception the program is ending with in $!.
def ends(what)
  pid = fork do
    $stdout.sync = true
    STDERR.reopen(File::NULL)
    yield
  end
  Process.wait(pid)
  p [what, $?.exitstatus, $?.termsig]
end

ends(:sees_it) { at_exit { p $! }; raise "one" }
ends(:sees_an_exit) { at_exit { p $!.status }; exit 3 }
ends(:sees_nothing) { at_exit { p $! } }
ends(:sees_the_last) { at_exit { p $!, $!.cause }; at_exit { raise "two" }; raise "one" }
ends(:rescued_inside) { at_exit { p $! }; at_exit { raise "two" rescue p $!.cause }; raise "one" }

ends(:exit_after_raise) { at_exit { exit 0 }; raise "boom" }
ends(:raise_after_exit) { at_exit { raise "x" }; exit 3 }
ends(:last_exit_wins) { at_exit { exit 4 }; at_exit { raise "b" } }
ends(:signal_over_exit) { at_exit { exit 9 }; raise Interrupt }
ends(:signal_over_raise) { at_exit { raise "x" }; raise SignalException, "TERM" }
ends(:signal_in_a_handler) { at_exit { raise Interrupt }; exit 3 }

ends(:trap_raises) { trap("EXIT") { p $!; raise "t" }; at_exit { p $! }; exit 5 }
ends(:trap_exits) { trap("EXIT") { exit 6 }; at_exit { p $! }; exit 5 }

# fork without a block: the child runs on, and ends like any program.
at_exit { puts "bye #{$!.inspect}" }
$stdout.flush
if (pid = fork)
  Process.wait(pid)
  p $?.exitstatus
else
  puts "child"
  exit 7
end
__END__
#<RuntimeError: one>
[:sees_it, 1, nil]
3
[:sees_an_exit, 3, nil]
nil
[:sees_nothing, 0, nil]
#<RuntimeError: two>
#<RuntimeError: one>
[:sees_the_last, 1, nil]
#<RuntimeError: one>
#<RuntimeError: one>
[:rescued_inside, 1, nil]
[:exit_after_raise, 0, nil]
[:raise_after_exit, 1, nil]
[:last_exit_wins, 4, nil]
[:signal_over_exit, nil, 2]
[:signal_over_raise, nil, 15]
[:signal_in_a_handler, nil, 2]
#<SystemExit: exit>
nil
[:trap_raises, 1, nil]
nil
[:trap_exits, 6, nil]
child
bye #<SystemExit: exit>
7
bye nil
