# A class whose parent only the run time knows reads, tests and writes its own
# constants, private ones and its parent's included.
class Base0
  FROM_PARENT = :fp
  class << self; def pick = self; end
end
class PC < Base0.pick
  J = 1
  private_constant :J
  def x = J
  p J, defined?(J), defined?(FROM_PARENT), FROM_PARENT
  J2 ||= 5
  J2 ||= 6
  FROM_PARENT ||= :mine
  p J2, FROM_PARENT, constants(false).sort
  def y = [defined?(J), defined?(FROM_PARENT), defined?(Nope), FROM_PARENT]
  T, U = 1, 2
  p T, U
  J2 += 1 rescue p($!)
  class Err < StandardError; end
  def z
    raise Err, "q"
  rescue Err, J2.class => e
    e.message
  end
  def w = Err.new("m").message
  case 1
  when Integer then W = 3
  end
  p W
  p binding.local_variables
  p instance_eval { J }, class_eval { W }
  remove_const(:W)
  p defined?(W)
  begin; W; rescue NameError; p $!.message, $!.name, $!.receiver; end
end
p PC.new.x, PC.new.y, PC.new.z, PC.new.w
__END__
1
"constant"
"constant"
:fp
5
:fp
[:J2]
1
2
3
[]
1
3
nil
"uninitialized constant PC::W"
:W
PC
1
["constant", "constant", nil, :fp]
"q"
"m"
#@ stderr
lang/constants/a_class_built_at_run_time_owns_its_constants.rb:19: warning: already initialized constant PC::J2
lang/constants/a_class_built_at_run_time_owns_its_constants.rb:12: warning: previous definition of J2 was here
