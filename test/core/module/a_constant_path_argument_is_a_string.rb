# The lookups that take a path refuse a value as a String argument does. The
# ones that take a single name say what the value is.
def try
  p yield
rescue TypeError => e
  puts "#{e.class}: #{e.message}"
end

[nil, 1, true].each do |name|
  try { Object.const_get(name) }
  try { Object.const_defined?(name) }
  try { Object.const_source_location(name) }
  try { Object.const_set(name, 1) }
end
__END__
TypeError: no implicit conversion of nil into String
TypeError: no implicit conversion of nil into String
TypeError: no implicit conversion of nil into String
TypeError: nil is not a symbol nor a string
TypeError: no implicit conversion of Integer into String
TypeError: no implicit conversion of Integer into String
TypeError: no implicit conversion of Integer into String
TypeError: 1 is not a symbol nor a string
TypeError: no implicit conversion of true into String
TypeError: no implicit conversion of true into String
TypeError: no implicit conversion of true into String
TypeError: true is not a symbol nor a string
