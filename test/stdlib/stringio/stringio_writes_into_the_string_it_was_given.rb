# `StringIO.new(string)` keeps the String itself, so the program that still
# holds it sees every write, and `string` answers that same object.
require "stringio"

text = +"hello"
io = StringIO.new(text)
io.seek(0, IO::SEEK_END)
io << " world"
io.puts "!"
p text, io.string.equal?(text)

io.pos = 0
io.write "J"
io.ungetc "ab"
io.pos = 20
io.write "z"
p text
io.truncate(3)
p text, io.pos

# A mode that truncates empties it, one that appends ignores the position,
# and a frozen one can only be read.
StringIO.new(text, "w")
p text
io = StringIO.new(text, "a+")
io.write "one"
io.rewind
io.write "two"
p text
io = StringIO.new("frozen".freeze)
begin
  io.write "x"
rescue IOError => e
  p e
end
begin
  StringIO.new("frozen".freeze, "w")
rescue SystemCallError => e
  p e
end

# The bytes a program changes behind the stream's back are what it reads.
text.replace("a\nb\n")
io = StringIO.new(text)
p io.gets
text << "c"
p io.read

# `dup` shares the position and the String, but not what is closed.
io = StringIO.new(+"abc")
copy = io.dup
io.getc
io.close_read
p copy.read, io.pos, io.closed_read?, copy.closed_read?
begin
  io.read
rescue IOError => e
  p e
end

# `StringIO.open` lets go of the String once its block is over.
kept = nil
p StringIO.open(+"abc") { |s| kept = s; s.read }
p kept.closed?, kept.string
__END__
"hello world!\n"
true
"abello world!\n\u0000\u0000\u0000\u0000\u0000\u0000z"
"abe"
21
""
"onetwo"
#<IOError: not opened for writing>
#<Errno::EACCES: Permission denied>
"a\n"
"b\nc"
"bc"
3
true
false
#<IOError: not opened for reading>
"abc"
true
nil
