# ruby 4.1's `String#tr` and `#tr!` also take one Hash that maps each
# character to what replaces it.
p "s".method(:tr).arity, "s".method(:tr!).arity
p "hello".tr("l" => "L", "h" => "j")
s = +"hello"
p s.tr!("z" => "y"), s.tr!("e" => "a"), s
__END__
-1
-1
"jeLLo"
nil
"hallo"
"hallo"
