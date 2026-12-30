# `IO.copy_stream` reads an object through `readpartial`, or `read` when it has
# none, always with a buffer, and writes one through `write`.
require "tempfile"
class Partial
  def initialize(*parts) = @parts = parts

  def readpartial(n, buffer)
    puts "readpartial #{n}"
    raise EOFError if @parts.empty?

    buffer.replace(@parts.shift)
  end
end

class Whole
  def initialize(*parts) = @parts = parts

  def read(n, buffer)
    puts "read #{n}"
    @parts.empty? ? nil : buffer.replace(@parts.shift)
  end
end

class Sink
  def write(s)
    puts "write #{s.inspect} #{s.encoding}"
    s.bytesize
  end
end

p IO.copy_stream(Partial.new("ab", "cd"), Sink.new)
p IO.copy_stream(Whole.new("ab", "", "never"), Sink.new)
p IO.copy_stream(Whole.new("ab", "cd"), Sink.new, 3)

Tempfile.create do |from|
  from.write "0123456789"
  from.flush
  p IO.copy_stream(from.path, Sink.new, nil, 7)
  from.rewind
  p from.getc
  p IO.copy_stream(from, Sink.new, 4), from.pos
  p IO.copy_stream(from, Sink.new, 2, 1), from.pos
  Tempfile.create do |to|
    to.write "head "
    p IO.copy_stream(from, to), to.pos, File.read(to.path)
    p IO.copy_stream(from.path, to.path), File.read(to.path)
  end
  begin
    IO.copy_stream(Partial.new, Sink.new, 1, 1)
  rescue ArgumentError => e
    p e
  end
  begin
    IO.copy_stream(File.open(from.path, "a"), Sink.new)
  rescue IOError => e
    p e
  end
end

# What is copied to a pipe arrives at once.
IO.popen("-", "r+") do |io|
  if io
    io.write "bar"
    p io.read(3)
  else
    IO.copy_stream(STDIN, STDOUT)
  end
end
__END__
readpartial 16384
write "ab" UTF-8
readpartial 16384
write "cd" UTF-8
readpartial 16384
4
read 16384
write "ab" UTF-8
read 16384
write "" UTF-8
2
read 3
write "ab" UTF-8
read 1
write "cd" UTF-8
read -1
4
write "789" ASCII-8BIT
3
"0"
write "1234" ASCII-8BIT
4
5
write "12" ASCII-8BIT
2
5
5
10
"head 56789"
10
"0123456789"
#<ArgumentError: cannot specify src_offset for non-IO>
#<IOError: not opened for reading>
"bar"
