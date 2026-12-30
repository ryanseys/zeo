# ruby 4.1's `Module#descendants`.
class Base; end
class Left < Base; end
class Right < Base; end
class Leaf < Left; end
p Base.descendants.map(&:name).sort
p Leaf.descendants
module Mix; end
class Right; include Mix; end
p Mix.descendants
p Module.instance_method(:descendants).owner
__END__
["Leaf", "Left", "Right"]
[]
[Right]
Module
