# A temporary name is anything but a path of constants. It names the modules
# below too, once each even where one refers back, and `nil` clears them all.

m = Module.new
["name", "Template['foo.rb']", "a::B", "A::b", "A::B::", "A::::B", "A=", "A:B", "Object", "A::B", "::A", "::A::B", ""].each do |name|
  m.set_temporary_name(name)
  p m.name
rescue ArgumentError
  p $!
end
m::N = Module.new
m::N::O = Module.new
m::N::Back = m
m.set_temporary_name "m"
p m::N.name, m::N::O.name, m::N::Back.name
m.set_temporary_name nil
p m::N.name, m::N::O.name, m.name
m::N::O.set_temporary_name "own"
p m::N::O.name, m::N.name
MM = m
p MM::N::O, m::N, m
__END__
"name"
"Template['foo.rb']"
"a::B"
"A::b"
"A::B::"
"A::::B"
"A="
"A:B"
#<ArgumentError: the temporary name must not be a constant path to avoid confusion>
#<ArgumentError: the temporary name must not be a constant path to avoid confusion>
#<ArgumentError: the temporary name must not be a constant path to avoid confusion>
#<ArgumentError: the temporary name must not be a constant path to avoid confusion>
#<ArgumentError: empty class/module name>
"m::N"
"m::N::O"
"m"
nil
nil
nil
"own"
nil
MM::N::O
MM::N
MM
