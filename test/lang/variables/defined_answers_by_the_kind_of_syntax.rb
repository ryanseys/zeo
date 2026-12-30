# `defined?` answers for most syntax from its kind alone, and evaluates
# nothing -- but an assignment inside it still declares its variable.
def boom = raise("evaluated")

p defined?(for n in 1..3 do boom end)
p defined?(while true do boom end)
p defined?(if boom then 1 end), defined?(boom ? 1 : 2), defined?(unless boom then 1 end)
p defined?(case boom when 1 then 2 end), defined?(case boom; in Integer then 2 end)
p defined?(boom && boom), defined?(boom || boom), defined?(!boom), defined?(not boom)
p defined?((boom rescue 1))
p defined?(def zork; end), defined?(class Zork; end), defined?(module Zork2; end)
p defined?(class << self; end)
p defined?((alias zork boom)), defined?((undef boom)), defined?(BEGIN_X = 1)
p defined?(-> { boom }), defined?(proc { boom }), defined?([1].each { boom })
p defined?(defined?(boom))
p defined?("a#{boom}"), defined?(:"a#{boom}"), defined?(/a#{boom}/), defined?(`#{boom}`)
p defined?(1..boom), defined?(1r), defined?(2i), defined?(__FILE__), defined?(__LINE__), defined?(__ENCODING__)
p defined?(boom => x1), defined?(boom in Integer)

p defined?(a = 1), defined?(a += 1), defined?(a ||= 1), defined?(a &&= 1)
p a
kept = 5
p defined?(kept = 1), kept
p defined?(@i = 1), defined?(@i ||= 1), defined?(@i)
p defined?($gg = 1), defined?($gg ||= 1), defined?($gg)
p defined?(KK = 1), defined?(KK ||= 1), defined?(KK), defined?(Object::KK ||= 1)
class A; attr_accessor :x; end
p defined?(A.new.x = 1), defined?(A.new.y = 1), defined?(A.new.x = nosuch)
p defined?(nosuch.x = 1), defined?(nosuch.x ||= 1), defined?(nosuch[1] ||= 1)
p defined?((m1, m2 = 1, 2)), m1, m2

p defined?(()), defined?(begin; end), defined?((nosuch)), defined?((boom)), defined?((1; nosuch))
p defined?(begin; nosuch; end), defined?(begin; boom; rescue; end), defined?(begin; boom; ensure; end)
p Object.const_defined?(:Zork), respond_to?(:zork, true)

def looped = [1].each { return defined?(break), defined?(next), defined?(return 1) }
p looped
__END__
"expression"
"expression"
"expression"
"expression"
"expression"
"expression"
"expression"
"expression"
"expression"
nil
nil
"expression"
"expression"
"expression"
"expression"
"expression"
"expression"
"expression"
"assignment"
"expression"
"expression"
"expression"
"expression"
"expression"
"expression"
"expression"
"expression"
"expression"
"expression"
"expression"
"expression"
"expression"
"expression"
"expression"
"expression"
"assignment"
"assignment"
"assignment"
"assignment"
nil
"assignment"
5
"assignment"
"assignment"
nil
"assignment"
"assignment"
nil
"assignment"
"assignment"
nil
"assignment"
"method"
nil
nil
nil
"assignment"
"assignment"
"assignment"
nil
nil
"nil"
"nil"
nil
"method"
"expression"
nil
"expression"
"expression"
false
false
["expression", "expression", "expression"]
