# `def obj.x` and `class << obj` work on the singleton class itself, so an
# object without `define_singleton_method`, or with one of its own, is fine.
o = BasicObject.new
def o.x = 1
p o.x
class << o
  def y = 2
  alias z y
  private def hidden = 3
end
p o.y, o.z
begin
  o.hidden
rescue NoMethodError => e
  puts e.message.sub(/0x\h+/, "0x")
end

class Bare < BasicObject
  def make
    def self.made = 4
    made
  end
end
p Bare.new.make

class Own
  def define_singleton_method(*) = raise("called")
  def singleton_class = raise("called")
end
own = Own.new
p(def own.go = 5)
class << own
  def come = 6
  self::HERE = 7
  attr_reader :at
end
p own.go, own.come

begin
  sym = :sym
  def sym.x = 1
rescue TypeError => e
  puts e.message.sub(/0x\h+/, "0x")
end
frozen = Object.new.freeze
begin
  def frozen.x = 1
rescue FrozenError => e
  puts e.message.sub(/0x\h+/, "0x")
end
__END__
1
2
2
private method 'hidden' called for #<BasicObject:0x>
4
:go
5
6
can't define singleton
can't modify frozen Object: #<Object:0x>
