# `refine` a class held in a variable, and `using` a constant whose module
# refines only when it runs.
module Tools
  [Integer, String].each do |c|
    refine(c) { def kind = "a #{self.class}" }
  end
  target = Array
  refine target do
    def kind = "an Array of #{map(&:kind).join(", ")}"
  end
end
using Tools
p 1.kind, "a".kind, [1, "b"].kind

Made = Module.new { refine(Float) { def kind = "a made #{self}" } }
using Made
p 1.5.kind, 1.kind
class Holder
  def self.build(target) = Module.new { refine(target) { def held = "held" } }
  Of = build(Symbol)
  using Of
  p :a.held
end
begin
  :a.held
rescue NoMethodError => e
  puts e.message
end
module Late
  refine(Tools.singleton_class) { def label = "Tools here" }
end
using Late
p Tools.label
p Late.refinements[0].target, Late.refinements[0]
__END__
"a Integer"
"a String"
"an Array of a Integer, a String"
"a made 1.5"
"a Integer"
"held"
undefined method 'held' for an instance of Symbol
"Tools here"
#<Class:Tools>
#<refinement:#<Class:Tools>@Late>
