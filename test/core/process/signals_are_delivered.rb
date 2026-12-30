# Real signals: trap runs its block, an untrapped INT or TERM raises in the
# main thread, and each interrupts a sleep.
$stdout.sync = true
puts trap("USR1") { |no| puts "handler #{Signal.signame(no)}" }
Process.kill(:USR1, Process.pid)

def waiting(sig)
  Thread.new { sleep 0.05; Process.kill(sig, Process.pid) }
  sleep 10
  puts "slept through #{sig}"
rescue SignalException => e
  p e.class, e.signo, e.message
end
waiting(:INT)
waiting(:TERM)
waiting(:HUP)

# A handler that raises raises out of whatever main was doing.
trap("USR2") { raise "from the handler" }
begin
  waiting(:USR2)
rescue RuntimeError => e
  puts e.message
end

# IGNORE and the empty string both ignore; the old handler comes back.
puts trap("USR2", "IGNORE").class
Process.kill(:USR2, Process.pid)
puts trap("USR2", "SIG_DFL").inspect
puts trap("USR2", nil).inspect
puts trap("USR2", "DEFAULT").inspect

# A trap interrupts a wait on a thread and on a child, then the wait resumes.
trap("USR1") { puts "again" }
Thread.new { sleep 0.05; Process.kill(:USR1, Process.pid) }
puts Thread.new { sleep 0.2; :joined }.value
child = spawn("sleep 0.3")
Thread.new { sleep 0.05; Process.kill(:USR1, Process.pid) }
Process.wait(child)
p $?.success?
__END__
DEFAULT
handler USR1
Interrupt
2
""
SignalException
15
"SIGTERM"
SignalException
1
"SIGHUP"
from the handler
Proc
"IGNORE"
"DEFAULT"
nil
again
joined
again
true
