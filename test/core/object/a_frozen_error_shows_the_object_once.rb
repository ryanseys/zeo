# The FrozenError message calls the object's own `inspect`, which may write to
# the object again: that inner refusal reads as ` ...`, and whatever else
# `inspect` raises is raised in its place.

class Scribbler
  def inspect = @seen = true
  def write = @written = true
end

one = Object.new
def one.inspect = @seen = true
def one.write = @written = true

[Scribbler.new, one].each do |object|
  object.freeze.write
rescue FrozenError => e
  p e.message, e.receiver.equal?(object)
end

class Broken
  def inspect = raise("no inspect")
  def write = @written = true
end

begin
  Broken.new.freeze.write
rescue => e
  p e.class, e.message
end

class Plain
  def inspect = "plain"
  def write = @written = true
end

begin
  Plain.new.freeze.write
rescue => e
  p e.message
end
__END__
"can't modify frozen Scribbler:  ..."
true
"can't modify frozen Object:  ..."
true
RuntimeError
"no inspect"
"can't modify frozen Plain: plain"
