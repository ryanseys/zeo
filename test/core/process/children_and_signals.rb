# A forked child keeps its traps and dies of its own signals.
$stdout.sync = true
trap("TERM") { puts "child cleaning up"; exit 3 }
ready, up = IO.pipe
child = fork { up.puts; sleep 10 }
ready.gets
trap("TERM", "DEFAULT")
Process.kill(:TERM, child)
Process.wait(child)
p $?.exitstatus, $?.signaled?

child = spawn("sleep 10")
p Process.kill("KILL", child)
Process.wait(child)
p $?.signaled?, $?.termsig, $?.exitstatus

begin
  Process.kill(:TERM, 2**22 + 1)
rescue Errno::ESRCH => e
  puts e.message
end
[:NOPE, "SIGNOPE"].each do |sig|
  Process.kill(sig, Process.pid)
rescue ArgumentError, Errno::EINVAL => e
  puts "#{e.class}: #{e.message}"
end
__END__
child cleaning up
3
false
1
true
9
nil
No such process
ArgumentError: unsupported signal 'SIGNOPE'
ArgumentError: unsupported signal 'SIGNOPE'
