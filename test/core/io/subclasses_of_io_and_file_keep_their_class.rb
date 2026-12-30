# An instance of a program's own subclass of IO or File is one of its class
# however it was made, and runs that class's `initialize`.
require "tmpdir"
DIR = Dir.mktmpdir
at_exit { Dir.each_child(DIR) { |f| File.delete("#{DIR}/#{f}") }; Dir.rmdir(DIR) }

class Reader < IO
  attr_reader :rest

  def initialize(fd, *rest)
    @rest = rest
    super(fd)
  end

  def gets(*) = "<#{super}>"
end

class Plain < IO; end

r, w = Plain.pipe
p r.class, w.class, r.instance_of?(Plain)
r.autoclose = false
x = Reader.new(r.fileno, 1, 2)
p x.class, x.rest, x.fileno == r.fileno
w.puts "hi", "yo"
p IO.select([x], nil, nil, 0)[0][0].equal?(x)
p x.gets, x.readline
p Plain.popen("true").class
p Class.new(IO).pipe.map(&:class).uniq.size

class Pipe < IO
  def initialize(fd, flags)
    $stdout.puts "initialize #{flags == File::WRONLY ? "w" : "r"}"
    super
  end
end
p Pipe.pipe.map(&:class)

class Named < File
  attr_reader :name

  def initialize(name)
    @name = name
    super("#{DIR}/#{name}", "w+")
  end

  def add(s)
    write(s)
    self
  end
end

f = Named.new("one")
p f.name, f.add("abc").class, f.pos, f.size, f.inspect.sub(DIR, "")
f.rewind
p f.read, f.close, f.closed?
Named.open("one") { |g| p g.name, g.class, g.add("q").flush.class }

class Other < File; end
g = Other.new("#{DIR}/one")
p g.class, g.read
p Other.open("#{DIR}/one").class, IO.copy_stream(g, "#{DIR}/two")
g.rewind
p IO.copy_stream(g, "#{DIR}/two"), File.read("#{DIR}/two")

g.instance_variable_set(:@v, 3)
def g.own = 1
d = g.dup
p d.class, d.instance_variables, d.respond_to?(:own)
c = g.clone
p c.class, c.instance_variables, c.own

made = Class.new(File) do
  attr_accessor :q
  def initialize(*)
    super
    @q = 1
  end
end
k = made.new("#{DIR}/one")
k.q += 1
p k.q, k.read

class Blank < File
  def initialize; end
end
begin
  Blank.new.read
rescue IOError => e
  p e
end
begin
  k.send(:initialize, "#{DIR}/one")
rescue RuntimeError => e
  p e
end
__END__
Plain
Plain
true
Reader
[1, 2]
true
true
"<hi\n>"
"yo\n"
Plain
1
initialize r
initialize w
[Pipe, Pipe]
"one"
Named
3
3
"#<Named:/one>"
"abc"
nil
true
"one"
Named
Named
Other
"q"
Other
0
1
"q"
Other
[:@v]
false
Other
[:@v]
1
2
"q"
#<IOError: uninitialized stream>
#<RuntimeError: reinitializing File>
