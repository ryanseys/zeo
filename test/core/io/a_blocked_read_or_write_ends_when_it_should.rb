# A thread waiting for input or for room can be killed, raised in, or told
# that its stream was closed, and never keeps the other threads waiting.
def waiting(io, &body)
  t = Thread.new do
    Thread.current.report_on_exception = false
    body.call(io)
  end
  Thread.pass until t.stop?
  t
end

r, w = IO.pipe
waiting(r, &:read).kill.join
puts "killed"

t = waiting(r, &:gets)
t.raise(ArgumentError, "from outside")
p((t.join rescue $!))

t = waiting(r, &:gets)
r.close
p((t.join rescue $!))
w.close

r, w = IO.pipe
t = waiting(w) { |io| io.write("x" * 1_000_000) }
w.close
p((t.join rescue $!).class)
r.close

# The other half of a duplex stream is free while one thread reads.
IO.popen("cat", "r+") do |io|
  reader = waiting(io, &:gets)
  io.puts "echoed"
  p reader.value
end

r, w = IO.pipe
r.timeout = 0.01
p((r.read(1) rescue $!))
p r.wait_readable(0.01), r.wait(0), w.wait_writable(0) == w
w << "x"
p r.wait(IO::READABLE, 0), r.read(1)
r.timeout = nil

trap(:USR1) { puts "trapped" }
Thread.new { Thread.pass until Thread.main.stop?; Process.kill(:USR1, $$); sleep 0.05; w << "after" }
p r.readpartial(10)
__END__
killed
#<ArgumentError: from outside>
#<IOError: stream closed in another thread>
IOError
"echoed\n"
#<IO::TimeoutError: Blocking operation timed out!>
nil
nil
true
1
"x"
trapped
"after"
