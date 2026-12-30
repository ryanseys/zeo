# `undef` after a `def` in one body leaves the name undefined, for the class
# and for everything below it.

def report(label)
  puts "#{label}: #{yield.inspect}"
rescue NameError => e
  puts "#{label}: #{e.class}: #{e.message}"
end

class Retired
  def first = 1
  undef first
  def second = 1
  undef_method :second
  def kept = 1
end

class Below < Retired
end

[Retired, Below].each do |c|
  report("#{c} own") { c.instance_methods(false) }
  report("#{c} defined?") { [:first, :second, :kept].map { |n| c.method_defined?(n) } }
  report("#{c} instance_method") { c.instance_method(:first) }
  report("#{c} call first") { c.new.first }
  report("#{c} call second") { c.new.second }
  report("#{c} listed") { c.instance_methods & [:first, :second, :kept] }
end

class Restored
  def value = 1
  undef_method :value
  def value = 2
end
report("defined again") { [Restored.new.value, Restored.instance_methods(false)] }
__END__
Retired own: [:kept]
Retired defined?: [false, false, true]
Retired instance_method: NameError: undefined method 'first' for class 'Retired'
Retired call first: NoMethodError: undefined method 'first' for an instance of Retired
Retired call second: NoMethodError: undefined method 'second' for an instance of Retired
Retired listed: [:kept]
Below own: []
Below defined?: [false, false, true]
Below instance_method: NameError: undefined method 'first' for class 'Below'
Below call first: NoMethodError: undefined method 'first' for an instance of Below
Below call second: NoMethodError: undefined method 'second' for an instance of Below
Below listed: [:kept]
defined again: [2, [:value]]
