# A name or value the operating system cannot hold raises; it never crashes
# and never changes the environment.
ENV.replace("A" => "1")

def try
  p yield
rescue SystemCallError, ArgumentError, TypeError => e
  puts "#{e.class}: #{e.message}"
end

try { ENV["a=b"] = "1" }
try { ENV[""] = "1" }
try { ENV["nul\0"] = "1" }
try { ENV["B"] = "nul\0" }
try { ENV["B"] = 1 }
try { ENV[1] }
try { ENV["wide".encode("UTF-16LE")] }
try { ENV.update("C" => "3", "x=y" => "4") }
try { ENV.replace("D" => 5) }
p ENV.to_h
__END__
Errno::EINVAL: Invalid argument - setenv(a=b)
Errno::EINVAL: Invalid argument - setenv()
ArgumentError: bad environment variable name: contains null byte
ArgumentError: bad environment variable value: contains null byte
TypeError: no implicit conversion of Integer into String
TypeError: no implicit conversion of Integer into String
ArgumentError: bad environment variable name: ASCII incompatible encoding: UTF-16LE
Errno::EINVAL: Invalid argument - setenv(x=y)
TypeError: no implicit conversion of Integer into String
{"A" => "1", "C" => "3"}
