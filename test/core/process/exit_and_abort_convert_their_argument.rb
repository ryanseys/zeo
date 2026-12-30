# exit takes true, false or an integer; abort a string. Anything else is a
# TypeError, not a quiet exit.
require "stringio"

[true, false, 7, 5.9, -2].each do |status|
  exit(status)
rescue SystemExit => e
  p [status, e.status, e.message]
end
[nil, "0", [0]].each do |status|
  Process.exit(status)
rescue TypeError => e
  puts e.message
end

message = Object.new
def message.to_str = "converted"
begin
  $stderr = StringIO.new
  abort message
rescue SystemExit => e
  shown, $stderr = $stderr.string, STDERR
  p e.message, e.status, shown
end
begin
  abort 123
rescue TypeError => e
  puts e.message
end

# In another thread, exit ends the program: the main thread unwinds.
exiting = Thread.new { exit 42 }
begin
  sleep
rescue SystemExit => e
  p [:main, e.status]
end
begin
  exiting.value
rescue SystemExit => e
  p [:thread, e.status]
end
__END__
[true, 0, "exit"]
[false, 1, "exit"]
[7, 7, "exit"]
[5.9, 5, "exit"]
[-2, -2, "exit"]
no implicit conversion of nil into Integer
no implicit conversion of String into Integer
no implicit conversion of Array into Integer
"converted"
1
"converted\n"
no implicit conversion of Integer into String
[:main, 42]
[:thread, 42]
