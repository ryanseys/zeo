# Class variables list in the order they were first assigned.
class CV; @@z = 1; @@a = 2; @@m = 3; @@b = 4; def self.r = remove_class_variable(:@@a); end
CV.r
p CV.class_variables, CV.dup.class_variables
__END__
[:@@z, :@@m, :@@b]
[:@@z, :@@m, :@@b]
