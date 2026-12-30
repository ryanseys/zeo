# `self.x op= v` and `self[i] op= v` call their reader and writer the way
# `self.x` does: a private one is reachable, in every compound form.
class Counter
  def run
    self.total ||= 4
    self.total += 1
    self.total &&= total * 2
    self[1] ||= 5
    self[1] += 1
    self[1] &&= self[1] * 10
    [total, self[1]]
  end

  private

  attr_accessor :total

  def [](i) = (@slots ||= {})[i]
  def []=(i, v)
    (@slots ||= {})[i] = v
  end
end
p Counter.new.run

# Another object's are still out of reach.
class Counter
  def other(o) = o.total += 1
end
begin
  Counter.new.other(Counter.new)
rescue NoMethodError => e
  puts e.message
end

# A splat index converts once, not once per read and write.
source = Object.new
def source.to_a = (puts "to_a"; [0])
list = [nil]
list[*source] ||= 1
list[*source] += 1
list[*source] &&= 7
p list
__END__
[10, 60]
private method 'total' called for an instance of Counter
to_a
to_a
to_a
[7]
