# `Klass.to_s` finds `Module#to_s` after everything nearer has said no. That is
# remembered, also in a program that defines other things at run time, and each
# way of putting something nearer has to show at the same call.
R = Class.new { def x = 1 }.new

module Named; end
module Late; def to_s = "Late"; end
module Early; end
class Plain; end
class Base; end
class Sub < Base; end
class Mixed; extend Early; end
class Odd; end
class Prep; end

ALL = [Plain, Base, Sub, Mixed, Odd, Prep, Named]
def names = ALL.map { |c| c.to_s }.join(" ")
def hits(x) = ALL.select { |c| c === x }.size

2.times { puts names, hits(Sub.new) }

Base.define_singleton_method(:to_s) { "base:#{name}" }
puts names
Odd.extend(Late)
puts names
Early.define_method(:to_s) { "early" }
puts names
Prep.singleton_class.prepend(Late)
puts names
Named.instance_eval { def to_s = "named" }
puts names
Base.singleton_class.remove_method(:to_s)
puts names

def label(c) = c.name
2.times { p label(Plain), label(Sub) }
Base.private_class_method(:name)
begin
  label(Sub)
rescue NoMethodError => e
  puts e.message
end
p label(Plain)
Module.send(:private, :name)
begin
  label(Plain)
rescue NoMethodError => e
  puts e.message
end
Module.send(:public, :name)
Object.define_method(:===) { |o| o.nil? }
puts hits(Sub.new)
Module.define_method(:to_s) { "module" }
puts names
Class.define_method(:to_s) { "class" }
puts names
Class.define_method(:===) { |o| true }
puts hits(nil)
Class.undef_method(:to_s)
begin
  names
rescue NoMethodError => e
  puts e.message
end
__END__
Plain Base Sub Mixed Odd Prep Named
2
Plain Base Sub Mixed Odd Prep Named
2
Plain base:Base base:Sub Mixed Odd Prep Named
Plain base:Base base:Sub Mixed Late Prep Named
Plain base:Base base:Sub early Late Prep Named
Plain base:Base base:Sub early Late Late Named
Plain base:Base base:Sub early Late Late named
Plain Base Sub early Late Late named
"Plain"
"Sub"
"Plain"
"Sub"
private method 'name' called for class Sub
"Plain"
private method 'name' called for class Plain
2
module module module early Late Late named
class class class early Late Late named
6
undefined method 'to_s' for class Plain
