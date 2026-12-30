# ruby 4.1's `&nil` parameter: the method says that it takes no block, and a
# call that passes one is an ArgumentError.
def m(a, &nil) = a
p method(:m).arity, method(:m).parameters
p m(1)
begin
  m(1) { 2 }
rescue ArgumentError => e
  p e.message
end
p proc { |&nil| }.parameters
__END__
1
[[:req, :a], [:noblock]]
1
"no block accepted"
[[:noblock]]
