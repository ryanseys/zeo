# `loop << loop` below is a cycle, built on purpose.
#@ gccheck: cycle leak: 1 objects (Array x1)
# `puts` and the rest end in the object's own `write`, and `readchar` and its
# kin in `getc` and `gets`: a subclass that defines those sees every call.
require "stringio"

class Loud < StringIO
  def write(*parts) = super(*parts.map { |part| part.to_s.upcase })
  def getc = "<#{super}>"
end

io = Loud.new
io.puts "one", ["two", [nil]], :three
io.print "a", 1
io << "b"
io.printf("%s-%d", "c", 2)
io.syswrite "d"
puts io.string
io.rewind
p io.readchar, io.getbyte
p io.dup.class, io.binmode.class, Loud.open("x") { |s| [s.class, s.read] }

loop = [1]
loop << loop
io = StringIO.new
io.puts loop
p io.string

class Silent < StringIO
  def initialize; end
end
begin
  Silent.new.read
rescue IOError => e
  p e
end

class Reopened < StringIO
  alias set_up initialize
  def initialize(text) = set_up(text * 2)
end
p Reopened.new("ab").read

p StringIO.instance_method(:puts).owner, StringIO.instance_method(:gets).owner
p StringIO.ancestors.take(4)
p IO.constants.grep(/generic/)

io = StringIO.new("x\ny")
io.gets
p $_
io.read
io.gets
p $_
__END__
ONE
TWO

THREE
A1BC-2D
"<O>"
78
Loud
Loud
[Loud, "x"]
"1\n[...]\n"
#<IOError: uninitialized stream>
"abab"
IO::generic_writable
StringIO
[StringIO, IO::generic_writable, IO::generic_readable, Enumerable]
[]
"x\n"
nil
