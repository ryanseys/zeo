# `Process.wait(0)` waits for the children in this process's own group, and a
# negative number for those of the group it names.
a = Process.spawn("sh -c exit", pgroup: true)
b = Process.spawn("sh -c exit")
p Process.wait(0) == b
p Process.wait(-a) == a
a = Process.spawn("sh -c exit", pgroup: true)
begin
  Process.wait(0)
rescue Errno::ECHILD => e
  p e
end
p Process.wait == a
__END__
true
true
#<Errno::ECHILD: No child processes>
true
