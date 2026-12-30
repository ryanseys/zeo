# A method's frame stays its own while the call stack grows far past it, while
# a fiber suspends inside it, and on every thread: the line it reports after
# the calls it made return is the line it is on.
def line = caller(1, 1).first[/:(\d+):/, 1].to_i
class Deep
  def down(n) = n == 0 ? 0 : 1 + down(n - 1)
  def across(n)
    a = line
    down(n)
    b = line
    b - a
  end
end
d = Deep.new
p d.across(3000), d.across(10)
p 4.times.map { |i| Thread.new { [d.across(2000 + i), d.across(1)] } }.map(&:value)
def suspended(n)
  return Fiber.yield(line) if n == 0
  r = suspended(n - 1)
  [r, line, caller(0).count { |l| l.include?("suspended") }]
end
fibers = [1, 40, 300].map { |n| Fiber.new { suspended(n) } }
p fibers.map(&:resume)
d.across(500)
p fibers.map { |f| f.resume(:back).flatten.last(4) }
def in_singleton
  o = Object.new
  before = line
  class << o
    $where = caller(0, 1).first[/:\d+:in/]
    def hi = :hi
  end
  [o.hi, line - before, $where]
end
p in_singleton
def overflow(n) = overflow(n + 1) + 1
2.times do
  overflow(0)
rescue SystemStackError => e
  p e.class, line
end
def after_rescue
  begin
    [1].each { |x| raise "in block #{line}" }
  rescue => e
    [e.message, line, e.backtrace_locations.first.lineno]
  end
end
p after_rescue
e = [1, 2, 3].each
p e.next, d.across(100), e.next, line
__END__
2
2
[[2, 2], [2, 2], [2, 2], [2, 2]]
[18, 18, 18]
[[:back, 20, 1], [20, 2, 20, 1], [20, 2, 20, 1]]
[:hi, 5, ":30:in"]
SystemStackError
40
SystemStackError
40
["in block 44", 46, 44]
1
2
2
51
