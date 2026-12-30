# ruby 4.1 lets one taker have a ractor's value once, names the ractor in the
# token a monitored port receives, and refuses to copy or move a Proc with a
# `Ractor::Error`.
Warning[:experimental] = false
r = Ractor.new { 42 }
p r.value
begin
  r.value
rescue Ractor::Error => e
  p e.message
end

port = Ractor::Port.new
done = Ractor.new { :ok }
done.join
p done.monitor(port)
token = port.receive
p token.class, token.last, token.first.equal?(done)

sink = Ractor.new { Ractor.receive }
[Thread.current, proc {}].each do |v|
  sink.send(v, move: true)
rescue Ractor::Error => e
  p e.message
end
begin
  sink.send(proc {})
rescue => e
  p e.class, e.message
end
p sink.alive?
sink.send(:done)
sink.join
p sink.alive?
__END__
42
"The value was already taken"
false
Array
:exited
true
"can not move a Thread object"
"can not move a Proc object"
Ractor::Error
"can not copy Proc object."
true
false
