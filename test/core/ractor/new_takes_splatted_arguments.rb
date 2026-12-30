Warning[:experimental] = false
args = [1, 2]
r = Ractor.new(*args) { |a, b| a + b }
p r.value
r = Ractor.new(*args, 3, name: "x") { |a, b, c| [a, b, c] }
p r.value, r.name
__END__
3
[1, 2, 3]
"x"
