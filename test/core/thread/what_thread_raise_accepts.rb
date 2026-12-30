# What `Thread#raise` accepts, and the cause each form leaves.

def show(label)
  r = yield
  puts "#{label}: #{r.inspect}"
rescue Exception => e
  puts "#{label}: #{e.class}: #{e.message}"
end
Thread.report_on_exception = false

# raise forms
show("raise class") { t = Thread.new { sleep }; Thread.pass until t.stop?; t.raise(ArgumentError, "bad"); t.join }
show("raise nothing") { t = Thread.new { sleep }; Thread.pass until t.stop?; t.raise; t.join }
show("raise cause") {
  t = Thread.new { sleep }; Thread.pass until t.stop?
  t.raise(ArgumentError, "bad", cause: IOError.new("c")); begin; t.join; rescue => e; e.cause; end }
show("raise only cause") { t = Thread.new { sleep }; Thread.pass until t.stop?; begin; t.raise(cause: IOError.new("c")); ensure; t.kill.join; end }
show("raise int") { t = Thread.new { sleep }; begin; t.raise(1); ensure; t.kill.join; end }
show("raise self") { Thread.current.raise("me") }
show("raise auto cause") {
  t = Thread.new { sleep }; Thread.pass until t.stop?
  begin; raise "first"; rescue; t.raise("second"); end
  begin; t.join; rescue => e; e.cause; end }
show("raise dead") { t = Thread.new { }; t.join; t.raise("x") }
__END__
raise class: ArgumentError: bad
raise nothing: RuntimeError: 
raise cause: #<IOError: c>
raise only cause: ArgumentError: only cause is given with no arguments
raise int: TypeError: exception class/object expected
raise self: RuntimeError: me
raise auto cause: #<RuntimeError: first>
raise dead: nil
