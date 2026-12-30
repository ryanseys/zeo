# `Enumerator::Chain#rewind` reaches only the parts a walk has begun, the last
# of them first.

class Part
  def initialize(name, fail: false)
    @name = name
    @fail = fail
  end

  def each
    raise "stop at #{@name}" if @fail
    yield @name
  end

  def rewind = puts("rewind #{@name}")
end

chain = Enumerator::Chain.new(Part.new(:a), Part.new(:b))
puts "before a walk"
chain.rewind
chain.each { |name| p name }
puts "after a walk"
chain.rewind
puts "again"
chain.rewind

partial = Enumerator::Chain.new(Part.new(:a), Part.new(:b, fail: true), Part.new(:c))
begin
  partial.each { |name| p name }
rescue => e
  puts e.message
end
partial.rewind

chain.each { |name| break if name == :a }
chain.rewind

Enumerator::Chain.new([1], 2..3).each { |n| p n }.rewind
__END__
before a walk
:a
:b
after a walk
rewind b
rewind a
again
:a
stop at b
rewind b
rewind a
rewind a
1
2
3
