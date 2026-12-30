# A refinement answers in front of the class it refines, so a method defined
# nearer the receiver still wins.
class Animal
  def name = "animal"
  def self.kind = "Animal.kind"
end
class Dog < Animal
  def name = "dog, a kind of #{super}"
  def self.kind = "Dog.kind"
end
class Cat < Animal
end
module Loud
  def name = "LOUD #{super}"
end
class Lion < Cat
  prepend Loud
  def name = "lion"
end
module Tame
  def name = "tame"
end

module Refined
  refine(Animal) do
    def name = "refined #{super}"
    def legs = 4
  end
  refine(Animal.singleton_class) { def kind = "refined kind" }
  refine(Object) do
    def to_s = "refined to_s"
    def name = "refined Object#name"
    def tag = "tag"
  end
  refine(Enumerable) do
    def map = "refined map"
    def first_word = "word"
  end
  refine(Lion) { def name = "refined lion, then #{super}" }
end
using Refined

p Animal.new.name
p Dog.new.name
p Cat.new.name
p Dog.new.legs
p Lion.new.name

one = Animal.new
def one.name = "just this one"
p one.name
p Animal.new.extend(Tame).name

p Animal.kind
p Dog.kind
p Cat.kind
p Animal.name
p Dog.tag

p 1.to_s
p :a.to_s
p Object.new.to_s
p [1].map { 2 }
p({ a: 1 }.map { 2 })
p (1..2).each_entry.map
p [1].first_word

p Dog.new.send(:name)
p Dog.new.method(:name).owner
p Cat.new.method(:name).owner.inspect
p Dog.new.respond_to?(:legs)

class Shy < Animal
  private def name = "shy"
end
begin
  Shy.new.name
rescue NoMethodError => e
  puts e.message[/private method 'name'/]
end

module Hidden
  refine(Dog) do
    private def secret = "secret"
    protected def family = "family"
  end
end
using Hidden
class Dog
  def ask(other) = other.family
  def own = secret
end
p Dog.new.ask(Dog.new)
p Dog.new.own
[-> { Dog.new.secret }, -> { Dog.new.family }, -> { Dog.new.public_send(:secret) }].each do |call|
  p call.call
rescue NoMethodError => e
  puts e.message
end
p Dog.new.send(:secret)
p Dog.new.respond_to?(:secret)
p Dog.new.respond_to?(:secret, true)
__END__
"refined animal"
"dog, a kind of animal"
"refined animal"
4
"refined lion, then LOUD lion"
"just this one"
"tame"
"refined kind"
"Dog.kind"
"refined kind"
"Animal"
"tag"
"1"
"a"
"refined to_s"
[2]
"refined map"
"refined map"
"word"
"dog, a kind of animal"
Dog
"#<refinement:Animal@Refined>"
true
private method 'name'
"family"
"secret"
private method 'secret' called for an instance of Dog
protected method 'family' called for an instance of Dog
private method 'secret' called for an instance of Dog
"secret"
false
true
