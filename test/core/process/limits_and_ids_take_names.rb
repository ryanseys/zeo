# getrlimit and setrlimit take a resource by name or number and convert what
# they are given; clock_gettime answers exactly in every unit.
p Process.getrlimit(:NOFILE) == Process.getrlimit("NOFILE")
p Process.getrlimit(:CORE).size
soft, hard = Process.getrlimit(:NOFILE)
Process.setrlimit(:NOFILE, 100, hard)
p Process.getrlimit(Process::RLIMIT_NOFILE)[0]
p Process.setrlimit(:CORE, 0, "INFINITY") rescue p $!.class
[-> { Process.getrlimit(:NOPE) }, -> { Process.getrlimit("nope") }, -> { Process.getrlimit(nil) },
 -> { Process.setrlimit(:CORE, :NOPE) }, -> { Process.setrlimit(:CORE, "NOPE") },
 -> { Process.setrlimit(:CORE, Object.new) }].each do |bad|
  bad.call
rescue ArgumentError, TypeError => e
  puts "#{e.class}: #{e.message}"
end

p Process.clock_gettime(Process::CLOCK_REALTIME, :nanosecond).class
p Process.clock_gettime(Process::CLOCK_REALTIME, nil).class
p Process.clock_getres(Process::CLOCK_MONOTONIC, :hertz).class
a = Process.clock_gettime(Process::CLOCK_MONOTONIC, :float_millisecond)
p Process.clock_gettime(:TIMES_BASED_CLOCK_PROCESS_CPUTIME_ID).class
p Process.clock_getres(:GETTIMEOFDAY_BASED_CLOCK_REALTIME, :microsecond)
p Process.clock_gettime(Process::CLOCK_MONOTONIC, :float_millisecond) >= a
[-> { Process.clock_gettime(:NOPE) }, -> { Process.clock_gettime(Process::CLOCK_REALTIME, :year) }].each do |bad|
  bad.call
rescue ArgumentError, SystemCallError => e
  puts "#{e.class}: #{e.message}"
end

p Process.argv0.frozen?, Process.argv0.equal?(Process.argv0)
p Process.last_status
begin
  Process.uid = "no_such_user_here"
rescue ArgumentError => e
  puts e.message
end
__END__
true
2
100
nil
ArgumentError: invalid resource name: NOPE
ArgumentError: invalid resource name: nope
TypeError: no implicit conversion of nil into Integer
ArgumentError: invalid resource value: NOPE
ArgumentError: invalid resource value: NOPE
TypeError: no implicit conversion of Object into Integer
Integer
Float
Float
Float
1
true
Errno::EINVAL: Invalid argument - clock_gettime(:NOPE)
ArgumentError: unexpected unit: year
true
true
nil
can't find user for no_such_user_here
