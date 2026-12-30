# `const_get`, `const_defined?` and `const_source_location` read a String as a
# path. A Symbol is one name, never a path.
module Outer
  X = 1
  class Inner
    Y = 2
    class Deep
      Z = 3
    end
  end
end

def report(label)
  puts "#{label}: #{yield.inspect}"
rescue NameError => e
  puts "#{label}: #{e.class}: #{e.message} [#{e.name.to_s.inspect}, #{e.receiver.inspect}]"
rescue TypeError => e
  puts "#{label}: #{e.class}: #{e.message}"
end

names = ["X", "::Outer", "::Outer::X", "Inner::Y", "Inner::Deep::Z", "Inner::Nope", "Inner::y",
         "Inner::", "::Inner", "::", "Inner::::Y", "Inner:Y", ":X", "", "X::Y"]
names.each do |name|
  report("get #{name.inspect}") { Outer.const_get(name) }
  report("get own #{name.inspect}") { Outer.const_get(name, false) }
  report("defined? #{name.inspect}") { Outer.const_defined?(name) }
  report("location #{name.inspect}") { Outer.const_source_location(name)&.last }
end
%i[X ::Outer Inner::Y y].each do |name|
  report("get #{name.inspect}") { Outer.const_get(name) }
  report("defined? #{name.inspect}") { Outer.const_defined?(name) }
  report("location #{name.inspect}") { Outer.const_source_location(name)&.last }
end

# Only the first segment reaches a top-level constant.
report("first segment") { Outer.const_get("String") }
report("later segment") { Outer.const_get("Inner::String") }
report("later segment, defined?") { Outer.const_defined?("Inner::String") }

report("const_set takes one name") { Outer.const_set("Inner::Q", 1) }
report("not a name") { Outer.const_get(1) }
report("not a name, nil") { Outer.const_defined?(nil) }
__END__
get "X": 1
get own "X": 1
defined? "X": true
location "X": 4
get "::Outer": Outer
get own "::Outer": Outer
defined? "::Outer": true
location "::Outer": 3
get "::Outer::X": 1
get own "::Outer::X": 1
defined? "::Outer::X": true
location "::Outer::X": 4
get "Inner::Y": 2
get own "Inner::Y": 2
defined? "Inner::Y": true
location "Inner::Y": 6
get "Inner::Deep::Z": 3
get own "Inner::Deep::Z": 3
defined? "Inner::Deep::Z": true
location "Inner::Deep::Z": 8
get "Inner::Nope": NameError: uninitialized constant Outer::Inner::Nope ["Nope", Outer::Inner]
get own "Inner::Nope": NameError: uninitialized constant Outer::Inner::Nope ["Nope", Outer::Inner]
defined? "Inner::Nope": false
location "Inner::Nope": nil
get "Inner::y": NameError: wrong constant name y ["y", Outer::Inner]
get own "Inner::y": NameError: wrong constant name y ["y", Outer::Inner]
defined? "Inner::y": NameError: wrong constant name y ["y", Outer::Inner]
location "Inner::y": NameError: wrong constant name y ["y", Outer::Inner]
get "Inner::": NameError: wrong constant name Inner:: ["Inner::", Outer]
get own "Inner::": NameError: wrong constant name Inner:: ["Inner::", Outer]
defined? "Inner::": NameError: wrong constant name Inner:: ["Inner::", Outer]
location "Inner::": NameError: wrong constant name Inner:: ["Inner::", Outer]
get "::Inner": NameError: uninitialized constant Inner ["Inner", Object]
get own "::Inner": NameError: uninitialized constant Inner ["Inner", Object]
defined? "::Inner": false
location "::Inner": nil
get "::": NameError: wrong constant name :: ["::", Outer]
get own "::": NameError: wrong constant name :: ["::", Outer]
defined? "::": NameError: wrong constant name :: ["::", Outer]
location "::": NameError: wrong constant name :: ["::", Outer]
get "Inner::::Y": NameError: wrong constant name Inner::::Y ["Inner::::Y", Outer::Inner]
get own "Inner::::Y": NameError: wrong constant name Inner::::Y ["Inner::::Y", Outer::Inner]
defined? "Inner::::Y": NameError: wrong constant name Inner::::Y ["Inner::::Y", Outer::Inner]
location "Inner::::Y": NameError: wrong constant name Inner::::Y ["Inner::::Y", Outer::Inner]
get "Inner:Y": NameError: wrong constant name Inner:Y ["Inner:Y", Outer]
get own "Inner:Y": NameError: wrong constant name Inner:Y ["Inner:Y", Outer]
defined? "Inner:Y": NameError: wrong constant name Inner:Y ["Inner:Y", Outer]
location "Inner:Y": NameError: wrong constant name Inner:Y ["Inner:Y", Outer]
get ":X": NameError: wrong constant name :X [":X", Outer]
get own ":X": NameError: wrong constant name :X [":X", Outer]
defined? ":X": NameError: wrong constant name :X [":X", Outer]
location ":X": NameError: wrong constant name :X [":X", Outer]
get "": NameError: wrong constant name  ["", Outer]
get own "": NameError: wrong constant name  ["", Outer]
defined? "": NameError: wrong constant name  ["", Outer]
location "": NameError: wrong constant name  ["", Outer]
get "X::Y": TypeError: X::Y does not refer to class/module
get own "X::Y": TypeError: X::Y does not refer to class/module
defined? "X::Y": TypeError: X::Y does not refer to class/module
location "X::Y": TypeError: X::Y does not refer to class/module
get :X: 1
defined? :X: true
location :X: 4
get :"::Outer": NameError: wrong constant name ::Outer ["::Outer", Outer]
defined? :"::Outer": NameError: wrong constant name ::Outer ["::Outer", Outer]
location :"::Outer": NameError: wrong constant name ::Outer ["::Outer", Outer]
get :"Inner::Y": NameError: wrong constant name Inner::Y ["Inner::Y", Outer]
defined? :"Inner::Y": NameError: wrong constant name Inner::Y ["Inner::Y", Outer]
location :"Inner::Y": NameError: wrong constant name Inner::Y ["Inner::Y", Outer]
get :y: NameError: wrong constant name y ["y", Outer]
defined? :y: NameError: wrong constant name y ["y", Outer]
location :y: NameError: wrong constant name y ["y", Outer]
first segment: String
later segment: NameError: uninitialized constant Outer::Inner::String ["String", Outer::Inner]
later segment, defined?: false
const_set takes one name: NameError: wrong constant name Inner::Q ["Inner::Q", Outer]
not a name: TypeError: no implicit conversion of Integer into String
not a name, nil: TypeError: no implicit conversion of nil into String
