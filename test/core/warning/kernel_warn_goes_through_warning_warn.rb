# `Kernel#warn` builds one message and hands it to `Warning.warn`, with the
# category as a keyword unless the replacement takes the message alone.
$stderr = $stdout
warn
warn []
warn "a", ["b", ["c"]], 3
warn "ends with a newline\n"
warn "none", category: nil
warn "deprecated is off", category: :deprecated
Warning[:deprecated] = true
warn "deprecated is on", category: :deprecated
Warning[:experimental] = false
warn "experimental is off", category: :experimental
p $-W, $-w, $-v
$VERBOSE = nil
warn "nothing"
p $-W
$-w = 1
p $VERBOSE, $-W
$-v = false
p $VERBOSE

warn "a string names one too", category: "deprecated"
begin
  warn "x", category: :nope
rescue ArgumentError => e
  puts e.message
end
begin
  warn "x", category: 5
rescue TypeError => e
  puts e.class
end
begin
  warn "x", uplevel: -1
rescue ArgumentError => e
  puts e.message
end
def outer(level) = warn("from", uplevel: level)
def far = warn("too far up", uplevel: 100)
short = Object.new
def short.write(*text) = $stdout.print(*text.map { it.sub(/^.*\//, "") })
$stderr = short
outer(0)
outer(1)
far

module Record
  def warn(message, **options)
    print "seen #{options}: "
    super
  end
end
Warning.extend(Record)
warn "through a module"
warn "with", category: :deprecated
warn "off", category: :experimental
eval("{a: 1, a: 2}", nil, "f.rb", 40)

def Warning.warn(message) = print("alone: ", message)
warn "one argument", category: :deprecated
eval("{a: 1,\na: 2}", nil, "f.rb", 40)
__END__
a
b
c
3
ends with a newline
none
deprecated is on
1
false
false
0
true
2
false
a string names one too
unknown category: nope
TypeError
negative level (-1)
kernel_warn_goes_through_warning_warn.rb:39: warning: from
kernel_warn_goes_through_warning_warn.rb:45: warning: from
warning: too far up
seen {category: nil}: through a module
seen {category: :deprecated}: with
seen {}: f.rb:40: warning: key :a is duplicated and overwritten on line 40
alone: one argument
alone: f.rb:40: warning: key :a is duplicated and overwritten on line 41
