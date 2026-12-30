# What a method's frame says its line is before, at and after its first
# statement: the backtrace of a first statement that raises, of a default
# argument that raises, and the events a TracePoint sees.
def first
  raise "first"
end

def second

  x = 1
  raise "second #{x}"
end

def default(a,
            b = raise("default"))
  b
end

def multiline(
  a
)
  a.
    nope
end

def caller_line = caller_locations(1, 1)[0].lineno

def at_first
  caller_line
end

[-> { first }, -> { second }, -> { default(1) }, -> { multiline(1) }].each do |l|
  l.call
rescue => e
  p e.message[/\A\w+ ?\w*/], e.backtrace_locations[0].lineno
end
p at_first

def traced(a)
  a + 1
  a + 2
end
events = []
tp = TracePoint.new(:call, :line, :return) do |t|
  events << [t.event, t.lineno] if t.method_id == :traced
end
tp.enable { traced(1) }
p events
__END__
"first"
5
"second 1"
11
"default"
15
"undefined method"
23
29
[[:call, 39], [:line, 40], [:line, 41], [:return, 42]]
