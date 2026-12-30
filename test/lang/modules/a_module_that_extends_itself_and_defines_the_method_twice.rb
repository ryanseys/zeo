# A module that extends itself answers with its own `def self.x` once that line
# has run, and `super` from there reaches the instance method.
module A
  def go = "A" + super
  extend self
end
class Module; def go = "module"; end
puts A.go
module B
  extend self
  def go = "b" + super
  def self.go = "self." + super
end
puts B.go
module E2; def go = "e" + super; end
module D; extend E2; extend self; def go = "d" + super; end
puts D.go
module F
  extend self
  def go = "b"
  def self.go = "self."
end
puts F.go
module G
  def go = "b"
  def self.go = "self."
  extend self
end
puts G.go
module H
  extend self
  def self.go = "self."
  def go = "b"
end
puts H.go
__END__
Amodule
self.bmodule
demodule
self.
self.
self.
