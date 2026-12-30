# `public :raise` in a class body re-declares the visibility of a method the
# class only inherits. The method keeps its body, and the class owns the entry
# only when the visibility really changed.

def report(label)
  puts "#{label}: #{yield.inspect}"
rescue Exception => e
  puts "#{label}: #{e.class}: #{e.message.sub(/0x\h+/, "0x")}"
end

class Opened
  public :raise, :format
end

report("raise is public") { Opened.new.raise(ArgumentError, "hey") }
report("format is public") { Opened.new.format("%05d", 42) }
report("a dynamic receiver") { [Opened.new].map { |o| o.format("%s", :a) } }
report("public_send") { Opened.new.public_send(:format, "x") }
report("respond_to?") { [Opened.new.respond_to?(:raise), Object.new.respond_to?(:raise)] }
report("owner") { [Opened.instance_method(:raise).owner, Opened.new.method(:raise).owner] }
report("own public list") { Opened.public_instance_methods(false).sort }
report("another class is unaffected") { Object.new.format("x") }

class Closed < Opened
  private :raise
end

report("private again") { Closed.new.raise("x") }
report("own private list") { Closed.private_instance_methods(false) }

class Guarded
  protected :to_s
  def show(other) = other.to_s.class
end

report("protected from outside") { Guarded.new.to_s }
report("protected from a peer") { Guarded.new.show(Guarded.new) }
report("protected list") { Guarded.protected_instance_methods(false) }

module Printing
  public :puts
end

class Printer
  include Printing
end

report("through a module") { Printer.new.puts("printed") }
report("module, dynamic") { Module.new { private :to_s }.private_instance_methods(false) }

class Array
  private :sum
end

report("a core class's own method") { [1].sum }
report("send still reaches it") { [1, 2].send(:sum) }
report("lists") { [Array.private_instance_methods(false).include?(:sum), Array.method_defined?(:sum)] }

class Integer
  private :succ
end

report("an Integer method") { 1.succ }

# Restating the visibility a method already has plants no entry.
class Base
  def shown = 1
  private def hidden = 1
end

class Restated < Base
  public :shown
  private :hidden
end

class Rescoped < Base
  private :shown
end

report("restated owner") { [Restated.instance_method(:shown).owner, Restated.instance_method(:hidden).owner] }
report("restated lists") { [Restated.instance_methods(false), Restated.private_instance_methods(false)] }
report("re-scoped owner") { Rescoped.instance_method(:shown).owner }
report("re-scoped lists") { [Rescoped.instance_methods(false), Rescoped.private_instance_methods(false)] }

added = []
Hooked = Class.new(Base) do
  define_singleton_method(:method_added) { |n| added << n }
  public :shown
  private :shown
  private :shown
end
report("method_added fires on a change") { added }

# One object.
one = Object.new
class << one
  public :format, :rand
  private :to_s
end
report("one object") { [one.format("%d", 1), one.rand(1)] }
report("one object, private") { one.to_s }
report("one object, lists") { [one.singleton_methods.sort, one.singleton_class.private_instance_methods(false)] }
report("one object, respond_to?") { [one.respond_to?(:format), Object.new.respond_to?(:format)] }

class Aliased
  alias_method :setup, :initialize
  alias fail! raise
end
report("an alias keeps its source's visibility") { Aliased.new.setup }
report("an alias of raise") { Aliased.new.fail!("x") }
__END__
raise is public: ArgumentError: hey
format is public: "00042"
a dynamic receiver: ["a"]
public_send: "x"
respond_to?: [true, false]
owner: [Opened, Opened]
own public list: [:format, :raise]
another class is unaffected: NoMethodError: private method 'format' called for an instance of Object
private again: NoMethodError: private method 'raise' called for an instance of Closed
own private list: [:raise]
protected from outside: NoMethodError: protected method 'to_s' called for an instance of Guarded
protected from a peer: String
protected list: [:to_s]
printed
through a module: nil
module, dynamic: [:to_s]
a core class's own method: NoMethodError: private method 'sum' called for an instance of Array
send still reaches it: 3
lists: [true, false]
an Integer method: NoMethodError: private method 'succ' called for an instance of Integer
restated owner: [Base, Base]
restated lists: [[], []]
re-scoped owner: Rescoped
re-scoped lists: [[], [:shown]]
method_added fires on a change: [:shown]
one object: ["1", 0]
one object, private: NoMethodError: private method 'to_s' called for #<Object:0x>
one object, lists: [[:format, :rand], [:to_s]]
one object, respond_to?: [true, false]
an alias keeps its source's visibility: NoMethodError: private method 'setup' called for an instance of Aliased
an alias of raise: NoMethodError: private method 'fail!' called for an instance of Aliased
