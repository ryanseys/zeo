# The frames of a class body the run time builds, and of what runs in it.
def h(s) = s.gsub(/0x\h+/, "0x").gsub(/^.*\//, "")
x = Object.new
class << x
  puts h(caller(0).join("\n"))
  [1].each { puts h(caller(0).join("\n")) }
end
module MM
  class P < Struct.new(:a)
    puts h(caller(0).join("\n"))
    p Module.nesting
    def n = Module.nesting
  end
end
p MM::P.new(1).n
class << x
  def n = Module.nesting
  begin; raise "z"; rescue => e; puts h(e.backtrace.join("\n")); end
end
puts h(x.n.inspect)
__END__
a_body_built_at_run_time_is_named_in_a_backtrace.rb:5:in 'singleton class'
a_body_built_at_run_time_is_named_in_a_backtrace.rb:4:in '<main>'
a_body_built_at_run_time_is_named_in_a_backtrace.rb:6:in 'block in singleton class'
a_body_built_at_run_time_is_named_in_a_backtrace.rb:6:in 'Array#each'
a_body_built_at_run_time_is_named_in_a_backtrace.rb:6:in 'singleton class'
a_body_built_at_run_time_is_named_in_a_backtrace.rb:4:in '<main>'
a_body_built_at_run_time_is_named_in_a_backtrace.rb:10:in '<class:P>'
a_body_built_at_run_time_is_named_in_a_backtrace.rb:9:in '<module:MM>'
a_body_built_at_run_time_is_named_in_a_backtrace.rb:8:in '<main>'
[MM::P, MM]
[MM::P, MM]
a_body_built_at_run_time_is_named_in_a_backtrace.rb:18:in 'singleton class'
a_body_built_at_run_time_is_named_in_a_backtrace.rb:16:in '<main>'
[#<Class:#<Object:0x>>]
