# A computed `require_relative` compiles its whole directory in name order, so
# the file that reopens `Many` is seen before the one that defines it, and
# both before the one whose `remove_const` makes `One` a run-time class.

def load_part(name) = require_relative("a_swept_file_reopens_a_class_another_removes/#{name}")
def many = RZ::Many

load_part("c_exp")
p many.new.a, RZ::Many.ancestors.first(3)
p RZ::Agg, many.new.b
load_part("b_int")
p RZ::One
__END__
1
[RZ::Many, RZ::One, Exception]
RZ::Agg
2
ArgumentError
